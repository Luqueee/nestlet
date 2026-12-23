"""Machines: starting them, and the handles that own or only watch them."""

from __future__ import annotations

import asyncio
import builtins
import os
from collections.abc import Generator, Iterator, Mapping, Sequence
from contextlib import suppress
from dataclasses import dataclass, replace
from enum import StrEnum
from functools import partial
from typing import Literal, TypedDict, Unpack

from ._aio import Pending, Resource, finish, join
from ._errors import (
    RESOURCE_EXHAUSTED,
    ConfigError,
    NestletError,
    ProtocolError,
    invalid_reply,
    refused,
)
from ._facade.errors_reasons import ErrorKind
from ._facade.exec import ExecResult, to_exec_result
from ._facade.files import FileWriteResult, to_file_write_result
from ._facade.image import Image
from ._facade.machine import MachineReply, MachineState, to_machine_reply
from ._facade.network import MachineForward, MachineNetwork, NetworkState
from ._facade.snapshot import RestoreReport, Snapshot, to_restore_report
from ._facade.system_disk import SystemDisk, to_system_disk
from ._facade.volume import MachineMount, VolumeCheckpointMode
from ._files import CHUNK_BYTES, exact_chunks, open_regular, size_of
from ._files import local_path as checked_path
from ._host import select
from ._images import Images
from ._plans import Mount, NetworkPlan, command_parts, network_parts
from ._process import (
    Process,
    ProcessExit,
    TerminalSize,
    arguments,
    start_process,
    to_process_exit,
)
from ._resources import SnapshotOptions, Snapshots
from ._session import Session, collected, operation, replayed
from ._session import request_id as new_request_id
from ._values import (
    MachineRef,
    checkpoint_mode,
    disk_ref,
    environment,
    image_ref,
    machine_ref,
    mebibytes,
    milliseconds,
    snapshot_ref,
    text,
    uint32,
    uint64,
    volume_ref,
)
from .machines.v1 import (
    exec_pb2,
    files_pb2,
    machine_list_pb2,
    machine_pb2,
    snapshot_pb2,
    system_disk_pb2,
    volume_pb2,
    workload_pb2,
)


class WorkloadState(StrEnum):
    STARTING = "starting"
    RUNNING = "running"
    EXITED = "exited"
    FAILED = "failed"


@dataclass(frozen=True, slots=True)
class WorkloadStatus:
    """The primary workload of a machine, as the host last saw it."""

    state: WorkloadState
    exit: ProcessExit | None
    failure: str | None
    cleanup_failure: str | None
    release_on_exit: bool


_WORKLOAD_STATES = {
    workload_pb2.WORKLOAD_STATE_STARTING: WorkloadState.STARTING,
    workload_pb2.WORKLOAD_STATE_RUNNING: WorkloadState.RUNNING,
    workload_pb2.WORKLOAD_STATE_EXITED: WorkloadState.EXITED,
    workload_pb2.WORKLOAD_STATE_FAILED: WorkloadState.FAILED,
}


def _workload_status(reply: machine_pb2.Machine) -> WorkloadStatus:
    value = reply.workload
    state = _WORKLOAD_STATES.get(value.state)
    if state is None:
        raise invalid_reply("workload")
    return WorkloadStatus(
        state,
        to_process_exit(value.exit) if value.HasField("exit") else None,
        value.failure or None,
        value.cleanup_failure or None,
        value.release_on_exit,
    )


class StartOptions(TypedDict, total=False):
    """The arguments of `Machines.start`, which documents them."""

    image: Image | str | None
    system: SystemDisk | str | None
    snapshot: Snapshot | str | None
    name: str | None
    cpus: int | None
    memory: str | None
    memory_mib: int | None
    network: NetworkPlan | Literal["dhcp"] | None
    mounts: Sequence[Mount]
    network_timeout: float | None
    start_timeout: float | None
    forward: int | None
    lease: bool
    detached: bool


class ForkOptions(TypedDict, total=False):
    """The arguments of `Machines.fork`, which documents them."""

    name: str | None
    cpus: int | None
    memory: str | None
    memory_mib: int | None
    network: NetworkPlan | Literal["dhcp"] | None
    volume_mode: VolumeCheckpointMode | Literal["shared", "copy"] | None


class MachineObserver(MachineRef):
    """A machine seen without owning it: nothing here keeps it alive or destroys it.

    The properties are what the host last said; `refresh` asks again.
    """

    def __init__(self, session: Session, reply: MachineReply) -> None:
        self._session = session
        self._last = reply
        self._network: MachineNetwork | None = None
        self._observe(reply.network, direct=True)

    def __repr__(self) -> str:
        return f"<{type(self).__name__} {self.id} {self.state}>"

    @property
    def id(self) -> str:
        return self._last.id

    @property
    def name(self) -> str | None:
        return self._last.name

    @property
    def state(self) -> MachineState:
        return self._last.state

    @property
    def mounts(self) -> tuple[MachineMount, ...]:
        """The mounts of a running machine; none once it has stopped."""
        return self._last.mounts

    @property
    def image_digest(self) -> str | None:
        """The digest of the image it booted; None for a system disk."""
        return self._last.image_digest

    @property
    def network(self) -> MachineNetwork | None:
        """What the guest last confirmed about its network."""
        return self._network

    @property
    def ip(self) -> str | None:
        """The confirmed IPv4 address of the guest."""
        return self._network.address if self._network else None

    @property
    def forward(self) -> MachineForward | None:
        """The loopback endpoint of the forwarded port, while the machine runs.

        It does not mean that the service in the guest is ready.
        """
        return self._last.forward if self.state is MachineState.RUNNING else None

    def _take(self, reply: MachineReply) -> None:
        """Adopts the answer to a request about this machine."""
        self._last = reply
        self._observe(reply.network, direct=True)

    def _observe(self, incoming: MachineNetwork | None, *, direct: bool) -> None:
        """Keeps the newest observation of the network.

        A reply without one only clears it when it answers a request about this machine. A status
        without a time replaces any: there was no guest to ask.
        """
        known = self._network
        if incoming is not None:
            if (
                known is None
                or known.observed_at is None
                or incoming.observed_at is None
                or incoming.observed_at >= known.observed_at
            ):
                known = incoming
        elif direct:
            known = None
        if (
            known is not None
            and known.state is NetworkState.CONFIGURED
            and self.state is not MachineState.RUNNING
        ):
            known = replace(
                known, state=NetworkState.UNKNOWN, address=None, prefix=None, gateway=None, dns=()
            )
        self._network = known

    async def _get(self, name: str) -> machine_pb2.Machine:
        with operation(name):
            return await self._session.unary(
                "GetMachine",
                machine_pb2.GetMachineRequest(machine_id=self.id),
                machine_pb2.Machine,
                5,
            )

    async def refresh(self) -> None:
        """Asks the host for the state of the machine."""
        self._take(to_machine_reply(await self._get("refresh"), self.id))

    async def workload(self) -> WorkloadStatus | None:
        """The workload of `Machine.start_workload`, if one was started."""
        reply = await self._get("workload")
        return _workload_status(reply) if reply.HasField("workload") else None

    def spawn(
        self,
        argv: Sequence[str] = (),
        *,
        env: Mapping[str, str] | None = None,
        cwd: str | None = None,
        user: str | None = None,
        stdin: bool = False,
        terminal: TerminalSize | None = None,
        image_default: bool = False,
    ) -> Pending[Process]:
        """Starts an interactive process in the running machine.

        `argv` are literal arguments, without a shell; `image_default` runs the command of the
        image instead. `env` is added to the environment of the machine, which inherits nothing
        from this process. `user` is `name[:group]`. With a `terminal`, error output comes through
        `stdout`.
        """
        return Pending(
            start_process(
                self._session,
                self.id,
                argv,
                env=env,
                cwd=cwd,
                user=user,
                stdin=stdin,
                terminal=terminal,
                image_default=image_default,
            )
        )


class Machine(MachineObserver, Resource):
    """A machine of this program. It ends with its `async with` block, `destroy` or its client."""

    def __init__(
        self, session: Session, reply: MachineReply, restored: RestoreReport | None = None
    ) -> None:
        super().__init__(session, reply)
        self._restored = restored
        self._owner: asyncio.Task[None] | None = None
        self._deleting: asyncio.Task[None] | None = None
        self._alone = False
        self.files = MachineFiles(session, self.id)

    @classmethod
    def start(cls, **options: Unpack[StartOptions]) -> Pending[Machine]:
        """Starts a machine without a client, with the options of `Machines.start`.

        It runs on a host of its own, chosen as `connect` does without arguments. That host ends
        with the machine, and so does anything forked from it: use `connect` to share one.
        """
        return Pending(_start_alone(options))

    @property
    def restored(self) -> RestoreReport | None:
        """What a machine made by `restore` still shares with its snapshot."""
        return self._restored

    def _take(self, reply: MachineReply) -> None:
        super()._take(reply)
        if self.state is MachineState.DESTROYED:
            self.abandon()

    async def _own(self) -> None:
        """Keeps the machine alive: the host reclaims it some time after this stream ends."""
        request = machine_pb2.OwnMachineRequest(machine_id=self.id)
        with suppress(NestletError), operation("own"):
            async with self._session.download(
                "OwnMachine", request, machine_pb2.Machine, None
            ) as replies:
                async for message in replies:
                    with suppress(ProtocolError):
                        reply = to_machine_reply(message, self.id)
                        if reply.state is MachineState.DESTROYED:
                            self._take(reply)
                        else:
                            self._observe(reply.network, direct=False)
        # The connection dropped, or the host replaced this owner: it knows what became of it.
        with suppress(NestletError):
            await self.refresh()

    async def exec(
        self,
        command: str | Sequence[str],
        *,
        timeout: float | None = None,
        max_output_bytes: int | None = None,
    ) -> ExecResult:
        """Runs a command as root and returns when it ends or a limit is reached.

        A string is a line for the guest's shell; a sequence is one program and its arguments.
        """
        argv, shell = command_parts("command", command)
        timeout_ms = milliseconds("timeout", timeout)
        request = exec_pb2.ExecMachineCommandRequest(
            machine_id=self.id,
            argv=argv,
            shell=shell,
            timeout_ms=timeout_ms,
            max_output_bytes=uint32("max_output_bytes", max_output_bytes),
        )
        with operation("exec"):
            reply = await self._session.unary(
                "ExecMachineCommand",
                request,
                exec_pb2.ExecMachineCommandResponse,
                (timeout_ms or 600_000) / 1000 + 30,
            )
        return to_exec_result(reply)

    async def stop(self) -> None:
        """Shuts the guest down and keeps its disk, for `restart`, `seal` or `images.commit`."""
        with operation("stop"):
            reply = await self._session.unary(
                "StopMachine",
                machine_pb2.StopMachineRequest(machine_id=self.id),
                machine_pb2.Machine,
                60,
            )
        self._take(to_machine_reply(reply, self.id))

    async def restart(self, *, start_timeout: float | None = None) -> None:
        """Boots the stopped machine again from its disk; memory and processes are gone."""
        timeout_ms = milliseconds("start_timeout", start_timeout)
        request = machine_pb2.RestartMachineRequest(
            machine_id=self.id, start_timeout_ms=timeout_ms, request_id=new_request_id()
        )
        with operation("restart"):
            reply = await self._session.unary(
                "RestartMachine", request, machine_pb2.Machine, max(180, timeout_ms / 1000 + 30)
            )
        self._take(to_machine_reply(reply, self.id))

    async def destroy(self) -> None:
        """Discards the machine and everything it owns. Safe to repeat.

        Cancelling the caller does not stop it. After `Machine.start` it also ends the machine's
        own host.
        """
        if self._alone:
            await self._session.close()
        else:
            await self.delete()

    async def _end(self) -> None:
        await self.destroy()

    async def delete(self) -> None:
        """`destroy`, but for the host of `Machine.start`. Internal."""
        if self.state is MachineState.DESTROYED:
            return
        if self._deleting is None or self._deleting.done():
            self._deleting = asyncio.create_task(self._delete())
        await join(self._deleting)

    async def _delete(self) -> None:
        with operation("destroy"):
            reply = await self._session.unary(
                "DeleteMachine",
                machine_pb2.DeleteMachineRequest(machine_id=self.id),
                machine_pb2.Machine,
                60,
                releasing=True,
            )
        self._take(to_machine_reply(reply, self.id))

    def abandon(self) -> None:
        """Stops keeping the machine alive, without destroying it.

        The host reclaims it some time later, and closing the client no longer destroys it.
        """
        if self._owner is not None:
            self._owner.cancel()
        self._session.live.discard(self)

    async def seal(self, disk_id: str) -> SystemDisk:
        """Shuts the machine down and publishes its disk as a new system disk."""
        request = system_disk_pb2.SealMachineRequest(
            machine_id=self.id, disk_id=text("disk_id", disk_id), request_id=new_request_id()
        )
        with operation("seal"):
            reply = await self._session.unary("SealMachine", request, system_disk_pb2.Disk, 300)
        disk = to_system_disk(reply)
        with suppress(NestletError):  # the disk exists; not seeing the new state must not hide it
            await self.refresh()
        return disk

    async def commit(self, tag: str) -> Image:
        """Publishes the disk of this stopped image machine as a new image."""
        return await Images(self._session).commit(self, tag)

    async def snapshot(self, name: str, **options: Unpack[SnapshotOptions]) -> Snapshot:
        """Saves the machine, as `Snapshots.create` does, and keeps it running."""
        return await Snapshots(self._session).create(self, name, **options)

    def fork(self, **options: Unpack[ForkOptions]) -> Pending[Machine]:
        """Starts a copy of this running machine, as `Machines.fork` does."""
        return Machines(self._session).fork(self, **options)

    async def start_workload(
        self,
        argv: Sequence[str] = (),
        *,
        image_default: bool = False,
        env: Mapping[str, str] | None = None,
        cwd: str | None = None,
        user: str | None = None,
        release_on_exit: bool = False,
        request_id: str | None = None,
    ) -> WorkloadStatus:
        """Starts the one primary workload, which does not depend on this program's connection.

        `release_on_exit` destroys the machine when the workload ends. Repeating a `request_id`
        returns the workload it started.
        """
        request = workload_pb2.StartMachineWorkloadRequest(
            request_id=request_id or new_request_id(),
            machine_id=self.id,
            image_default=image_default,
            argv=arguments(argv),
            env=environment(env),
            cwd=cwd or "",
            user=user or "",
            release_on_exit=release_on_exit,
        )
        reply = await replayed(
            "start_workload",
            partial(self._session.unary, "StartMachineWorkload", request, machine_pb2.Machine, 180),
        )
        return _workload_status(reply)

    async def renew_lease(self) -> float | None:
        """Extends the lease of a machine started with `lease`; returns the seconds it has left."""
        return await Machines(self._session).renew_lease(self.id)


async def _start_alone(options: StartOptions) -> Machine:
    session = select()
    try:
        machine = await Machines(session).start(**options)
    except BaseException as error:
        try:
            await finish(session.close())
        except Exception as failure:
            raise error from failure
        raise
    machine._alone = True
    return machine


class MachineFiles:
    """Files of a running machine."""

    def __init__(self, session: Session, machine_id: str) -> None:
        self._session = session
        self._machine_id = machine_id

    async def read(self, path: str, *, max_bytes: int | None = None) -> bytes:
        """Reads a whole file into memory."""
        request = files_pb2.DownloadMachineFileRequest(
            machine_id=self._machine_id, path=path, max_bytes=uint64("max_bytes", max_bytes)
        )
        with operation("files.read"):
            await self._session.require("files.read", "files")
            async with self._session.download(
                "DownloadMachineFile", request, files_pb2.DownloadMachineFileResponse, 600
            ) as replies:
                return b"".join([reply.data async for reply in replies])

    async def write(
        self, path: str, data: bytes | str, *, mode: int | None = None
    ) -> FileWriteResult:
        """Creates or atomically replaces a file; text is written as UTF-8.

        The directory must exist, and a link at `path` is refused.
        """
        content = memoryview(data.encode() if isinstance(data, str) else data)
        parts = (
            bytes(content[start : start + CHUNK_BYTES])
            for start in range(0, len(content), CHUNK_BYTES)
        )
        return await self._write("files.write", path, mode, len(content), parts)

    async def upload(
        self, local_path: str | os.PathLike[str], remote_path: str, *, mode: int | None = None
    ) -> FileWriteResult:
        """Writes the content of a local regular file; one that changes meanwhile is an error."""
        source = checked_path("local_path", local_path)
        with await finish(asyncio.to_thread(open_regular, "local_path", source)) as file:
            size = size_of(file)
            parts = exact_chunks("local_path", file, size)
            return await self._write("files.upload", remote_path, mode, size, parts)

    async def _write(
        self,
        name: str,
        path: str,
        mode: int | None,
        size: int,
        parts: Iterator[bytes],
    ) -> FileWriteResult:
        header = files_pb2.WriteFileHeader(
            machine_id=self._machine_id, path=path, mode=uint32("mode", mode)
        )

        def requests() -> Generator[files_pb2.UploadMachineFileRequest, None, None]:
            yield files_pb2.UploadMachineFileRequest(header=header)
            for part in parts:
                yield files_pb2.UploadMachineFileRequest(data=part)

        with operation(name):
            capabilities = await self._session.require(name, "files")
            if size > capabilities.max_file_bytes:
                raise refused(name, ErrorKind.FILE_TOO_LARGE, RESOURCE_EXHAUSTED)
            reply = await self._session.upload(
                "UploadMachineFile", requests(), files_pb2.UploadMachineFileResponse, 600
            )
        return to_file_write_result(reply)


class Machines:
    """The machines of a host."""

    def __init__(self, session: Session) -> None:
        self._session = session

    def start(
        self,
        *,
        image: Image | str | None = None,
        system: SystemDisk | str | None = None,
        snapshot: Snapshot | str | None = None,
        name: str | None = None,
        cpus: int | None = None,
        memory: str | None = None,
        memory_mib: int | None = None,
        network: NetworkPlan | Literal["dhcp"] | None = None,
        mounts: Sequence[Mount] = (),
        network_timeout: float | None = None,
        start_timeout: float | None = None,
        forward: int | None = None,
        lease: bool = False,
        detached: bool = False,
    ) -> Pending[Machine]:
        """Boots a machine on a disk of its own.

        Args:
            image: An image of the host, or a tag or digest. Its command is not run.
            system: A sealed system disk, or its id.
            snapshot: A snapshot taken without memory, or its name.
            cpus: By default 1, or what the source of the snapshot had.
            memory: A size such as `"512MiB"` or `"2GB"`, rounded up to whole MiB. By default
                512 MiB, or what the source of the snapshot had. `memory_mib` is the same in MiB.
            network: A plan from `Network`; none by default.
            mounts: The volumes the guest sees, and where.
            network_timeout: Seconds to wait for the guest to confirm its address.
            forward: A TCP port of the guest to publish on this computer's loopback address.
            lease: The host destroys it unless `renew_lease` is called in time, instead of when
                this program's connection ends.
            detached: It outlives this client; only on a host in another process.
        """
        return Pending(
            self._start(
                image=image,
                system=system,
                snapshot=snapshot,
                name=name,
                cpus=cpus,
                memory=memory,
                memory_mib=memory_mib,
                network=network,
                mounts=mounts,
                network_timeout=network_timeout,
                start_timeout=start_timeout,
                forward=forward,
                lease=lease,
                detached=detached,
            )
        )

    async def _start(
        self,
        *,
        image: Image | str | None,
        system: SystemDisk | str | None,
        snapshot: Snapshot | str | None,
        name: str | None,
        cpus: int | None,
        memory: str | None,
        memory_mib: int | None,
        network: NetworkPlan | Literal["dhcp"] | None,
        mounts: Sequence[Mount],
        network_timeout: float | None,
        start_timeout: float | None,
        forward: int | None,
        lease: bool,
        detached: bool,
    ) -> Machine:
        if sum(source is not None for source in (image, system, snapshot)) != 1:
            raise ConfigError("image", "give exactly one of image, system and snapshot")
        if lease and detached:
            raise ConfigError("detached", "cannot be combined with lease")
        if detached and self._session.embedded:
            raise ConfigError("detached", "needs a host that outlives this process")
        bridge, nat = network_parts(network)
        timeout_ms = milliseconds("start_timeout", start_timeout)
        request = machine_pb2.CreateMachineRequest(
            request_id=new_request_id(),
            name=name or "",
            cpus=uint32("cpus", cpus),
            memory_mib=mebibytes(memory, memory_mib),
            network=bridge,
            nat=nat,
            mounts=[_mount(mount) for mount in mounts],
            network_timeout_ms=milliseconds("network_timeout", network_timeout),
            start_timeout_ms=timeout_ms,
            guest_tcp_port=uint32("forward", forward),
        )
        if lease:
            request.ownership_mode = workload_pb2.OWNERSHIP_MODE_LEASE
        elif detached:
            request.ownership_mode = workload_pb2.OWNERSHIP_MODE_DETACHED
        needed = ["system_disks"]
        if system is not None:
            request.disk_id = disk_ref("system", system)
        elif image is not None:
            request.image.CopyFrom(image_ref("image", image))
            needed.append("images")
        elif snapshot is not None:
            request.snapshot, request.snapshot_id = snapshot_ref("snapshot", snapshot)
            needed.append("disk_snapshots")
        for capability in needed:
            await self._session.require("start", capability)
        reply = await replayed(
            "start",
            partial(
                self._session.unary,
                "CreateMachine",
                request,
                machine_pb2.Machine,
                max(180, timeout_ms / 1000 + 30),
            ),
        )
        return self._adopt(reply, lease=lease, detached=detached)

    def _adopt(
        self,
        reply: machine_pb2.Machine,
        *,
        lease: bool = False,
        detached: bool = False,
        restored: RestoreReport | None = None,
    ) -> Machine:
        """Makes the handle of a new machine, and keeps it alive as it was started to be."""
        machine = Machine(self._session, to_machine_reply(reply), restored)
        if machine.state is not MachineState.DESTROYED and not detached:
            self._session.live.add(machine)
            if not lease:
                machine._owner = self._session.background(machine._own())
        return machine

    def fork(
        self,
        source: MachineRef | str,
        *,
        name: str | None = None,
        cpus: int | None = None,
        memory: str | None = None,
        memory_mib: int | None = None,
        network: NetworkPlan | Literal["dhcp"] | None = None,
        volume_mode: VolumeCheckpointMode | Literal["shared", "copy"] | None = None,
    ) -> Pending[Machine]:
        """Starts a copy of a running machine with a cold boot from its disk.

        `volume_mode` says whether the copy mounts the same volumes or copies of them; it is
        required when the source has mounts. CPUs and memory are those of the source by default.
        """
        return Pending(
            self._fork(
                source,
                name=name,
                cpus=cpus,
                memory_mib=(memory, memory_mib),
                network=network,
                volume_mode=volume_mode,
            )
        )

    async def _fork(
        self,
        source: MachineRef | str,
        *,
        name: str | None,
        cpus: int | None,
        memory_mib: tuple[str | None, int | None],
        network: NetworkPlan | Literal["dhcp"] | None,
        volume_mode: VolumeCheckpointMode | Literal["shared", "copy"] | None,
    ) -> Machine:
        bridge, nat = network_parts(network)
        request = machine_pb2.ForkMachineRequest(
            request_id=new_request_id(),
            source=machine_ref("source", source),
            name=name or "",
            cpus=uint32("cpus", cpus),
            memory_mib=mebibytes(*memory_mib),
            network=bridge,
            nat=nat,
            volume_mode=checkpoint_mode(volume_mode),
        )
        await self._session.require("fork", "live_disk_capture")
        reply = await replayed(
            "fork",
            partial(self._session.unary, "ForkMachine", request, machine_pb2.Machine, 400),
        )
        return self._adopt(reply)

    def restore(
        self,
        snapshot: Snapshot | str,
        *,
        name: str | None = None,
        start_timeout: float | None = None,
    ) -> Pending[Machine]:
        """Continues a snapshot taken with its memory, in a new machine. Never a cold boot."""
        return Pending(self._restore(snapshot, name, start_timeout))

    async def _restore(
        self, snapshot: Snapshot | str, name: str | None, start_timeout: float | None
    ) -> Machine:
        snapshot_name, snapshot_id = snapshot_ref("snapshot", snapshot)
        timeout_ms = milliseconds("start_timeout", start_timeout)
        request = snapshot_pb2.RestoreSnapshotRequest(
            request_id=new_request_id(),
            snapshot=snapshot_name,
            snapshot_id=snapshot_id,
            name=name or "",
            start_timeout_ms=timeout_ms,
        )
        await self._session.require("restore", "memory_checkpoint")
        reply = await replayed(
            "restore",
            partial(
                self._session.unary,
                "RestoreSnapshot",
                request,
                snapshot_pb2.RestoreSnapshotResponse,
                max(360, timeout_ms / 1000 + 30),
            ),
        )
        return self._adopt(reply.machine, restored=to_restore_report(reply))

    async def list(self) -> builtins.list[MachineReply]:
        """Every machine of the caller on the host, including those of other clients."""

        async def page(token: str) -> tuple[builtins.list[MachineReply], str]:
            reply = await self._session.unary(
                "ListMachines",
                machine_list_pb2.ListMachinesRequest(page_token=token),
                machine_list_pb2.ListMachinesResponse,
                5,
            )
            return [to_machine_reply(item) for item in reply.machines], reply.next_page_token

        with operation("list"):
            return await collected(page)

    async def open(self, id: str) -> MachineObserver:
        """Watches a machine that something else owns."""
        with operation("open"):
            reply = await self._session.unary(
                "GetMachine",
                machine_pb2.GetMachineRequest(machine_id=text("id", id)),
                machine_pb2.Machine,
                5,
            )
        return MachineObserver(self._session, to_machine_reply(reply))

    async def renew_lease(self, id: str) -> float | None:
        """Extends the lease of a machine by id; returns the seconds it has left."""
        with operation("renew_lease"):
            reply = await self._session.unary(
                "RenewMachineLease",
                workload_pb2.RenewMachineLeaseRequest(machine_id=text("id", id)),
                machine_pb2.Machine,
                5,
            )
        return reply.lease_remaining_ms / 1000 if reply.HasField("lease_remaining_ms") else None

    async def delete(self, id: str) -> None:
        """Destroys a machine by id, such as a detached one."""
        with operation("destroy"):
            await self._session.unary(
                "DeleteMachine",
                machine_pb2.DeleteMachineRequest(machine_id=text("id", id)),
                machine_pb2.Machine,
                60,
            )


def _mount(mount: Mount) -> volume_pb2.Mount:
    if not isinstance(mount, Mount):
        raise ConfigError("mounts", "must be a sequence of Mount")
    name, id = volume_ref("mounts", mount.volume)
    return volume_pb2.Mount(
        volume=name,
        volume_id=id,
        path=mount.path,
        read_only=mount.read_only,
        guest_uid=uint32("guest_uid", mount.guest_uid) or None,
        guest_gid=uint32("guest_gid", mount.guest_gid) or None,
    )
