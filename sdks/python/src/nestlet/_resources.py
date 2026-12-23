"""The volumes, snapshots and system disks of a host."""

from __future__ import annotations

import asyncio
import os
from functools import partial
from typing import Literal, TypedDict, Unpack

from ._aio import finish
from ._errors import ConfigError
from ._facade.snapshot import Snapshot, to_snapshot
from ._facade.system_disk import SystemDisk, to_system_disk
from ._facade.volume import Volume, VolumeCheckpointMode, to_volume
from ._files import local_path, open_regular
from ._session import Session, collected, operation, replayed, request_id
from ._values import (
    MachineRef,
    checkpoint_mode,
    disk_ref,
    machine_ref,
    milliseconds,
    snapshot_ref,
    text,
    volume_ref,
)
from .machines.v1 import snapshot_pb2, system_disk_pb2, volume_pb2


class Volumes:
    """The directory volumes of a host."""

    def __init__(self, session: Session) -> None:
        self._session = session

    async def create(self, name: str, *, path: str | os.PathLike[str] | None = None) -> Volume:
        """Creates a volume, in the host's own directory or for the existing directory `path`."""
        text("name", name)
        source = None if path is None else local_path("path", path)
        with operation("volumes.create"):
            await self._session.require("volumes.create", "volumes")
            reply = await self._session.unary(
                "CreateVolume",
                volume_pb2.CreateVolumeRequest(name=name, path=source),
                volume_pb2.Volume,
                60,
            )
        return to_volume(reply)

    async def open(self, volume: Volume | str) -> Volume:
        """Finds a volume by name; one that was created again is not the volume of an old handle."""
        name, id = volume_ref("volume", volume)
        with operation("volumes.open"):
            await self._session.require("volumes.open", "volumes")
            reply = await self._session.unary(
                "GetVolume", volume_pb2.GetVolumeRequest(name=name, id=id), volume_pb2.Volume, 5
            )
        return to_volume(reply)

    async def remove(self, volume: Volume | str) -> Volume:
        """Deletes a volume that no machine mounts. A directory of the caller keeps its files."""
        name, id = volume_ref("volume", volume)
        with operation("volumes.remove"):
            await self._session.require("volumes.remove", "volumes")
            reply = await self._session.unary(
                "DeleteVolume",
                volume_pb2.DeleteVolumeRequest(name=name, id=id),
                volume_pb2.Volume,
                60,
            )
        return to_volume(reply)


class SnapshotOptions(TypedDict, total=False):
    memory: bool
    """Also saves the memory, for `restore`. Not available for a machine that runs an image."""
    timeout: float | None
    volume_mode: VolumeCheckpointMode | Literal["shared", "copy"] | None
    """What a snapshot with memory does with mounted volumes: refer to them, or copy them."""


class Snapshots:
    """The snapshots of a host."""

    def __init__(self, session: Session) -> None:
        self._session = session

    async def create(
        self, source: MachineRef | str, name: str, **options: Unpack[SnapshotOptions]
    ) -> Snapshot:
        """Saves the disk of a running machine under a name and keeps the machine running.

        A snapshot of the disk stays until it is removed; one with `memory` lives as long as the
        host's session.
        """
        memory = options.get("memory", False)
        timeout = milliseconds("timeout", options.get("timeout"))
        request = snapshot_pb2.CreateSnapshotRequest(
            request_id=request_id(),
            source=machine_ref("source", source),
            name=text("name", name),
            timeout_ms=timeout,
            volume_mode=checkpoint_mode(options.get("volume_mode")),
            kind="SNAPSHOT_KIND_MEMORY" if memory else "SNAPSHOT_KIND_DISK",
        )
        # A host without the capability would ignore the kind and save memory.
        await self._session.require("snapshot", "memory_checkpoint" if memory else "disk_snapshots")
        send = partial(
            self._session.unary,
            "CreateSnapshot",
            request,
            snapshot_pb2.Snapshot,
            max(300, timeout / 1000 + 30),
        )
        return to_snapshot(await replayed("snapshot", send))

    async def list(self) -> list[Snapshot]:
        async def page(token: str) -> tuple[list[Snapshot], str]:
            reply = await self._session.unary(
                "ListSnapshots",
                snapshot_pb2.ListSnapshotsRequest(page_token=token),
                snapshot_pb2.ListSnapshotsResponse,
                5,
            )
            return [to_snapshot(item) for item in reply.snapshots], reply.next_page_token

        with operation("snapshots.list"):
            return await collected(page)

    async def open(self, snapshot: Snapshot | str) -> Snapshot:
        name, id = snapshot_ref("snapshot", snapshot)
        with operation("snapshots.open"):
            reply = await self._session.unary(
                "GetSnapshot",
                snapshot_pb2.GetSnapshotRequest(name=name, id=id),
                snapshot_pb2.Snapshot,
                5,
            )
        return to_snapshot(reply)

    async def remove(self, snapshot: Snapshot | str) -> Snapshot:
        """Deletes a snapshot. Machines started or restored from it keep running."""
        name, id = snapshot_ref("snapshot", snapshot)
        with operation("snapshots.remove"):
            reply = await self._session.unary(
                "DeleteSnapshot",
                snapshot_pb2.DeleteSnapshotRequest(name=name, id=id),
                snapshot_pb2.Snapshot,
                5,
            )
        return to_snapshot(reply)


class Disks:
    """The sealed system disks of a host."""

    def __init__(self, session: Session) -> None:
        self._session = session

    async def open(self, id: str) -> SystemDisk:
        request = system_disk_pb2.GetDiskRequest(disk_id=disk_ref("id", id))
        with operation("disks.open"):
            await self._session.require("disks.open", "system_disks")
            reply = await self._session.unary("GetDisk", request, system_disk_pb2.Disk, 120)
        return to_system_disk(reply)

    async def import_file(self, path: str | os.PathLike[str], *, id: str, role: str) -> SystemDisk:
        """Copies a standalone QCOW2 image into the embedded engine's store under `id`."""
        source = local_path("path", path)
        text("id", id)
        text("role", role)
        if not self._session.embedded:
            raise ConfigError("import_file", "requires the embedded engine")
        with (
            await finish(asyncio.to_thread(open_regular, "path", source, links=True)) as file,
            operation("disks.import_file"),
        ):
            reply = await self._session.import_disk(file.fileno(), id, role, system_disk_pb2.Disk)
        return to_system_disk(reply)
