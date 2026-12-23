"""The Python SDK as the scenarios see it: each neutral operation mapped to its public API.

Only `machines.own` and `machines.ownership` speak the protocol, for what the SDK does not expose.
`nestlet` is imported where it is used, so that the table can be checked without the SDK.
"""

from __future__ import annotations

import asyncio
import contextlib
import http.client
import itertools
import tempfile
from collections.abc import Awaitable, Callable, Iterable
from pathlib import Path
from typing import TYPE_CHECKING, Any

from .values import Failure, snake

if TYPE_CHECKING:
    import grpc

    from nestlet import Client, Process, ProcessOutput

Args = dict[str, Any]
Operation = Callable[["Client", Args, Any], Awaitable[Any]]

_AFTER_SECONDS = 10.0
_SERVICE = "/nestlet.machines.v1.MachinesService/"


def _network(value: Any) -> Any:
    from nestlet import Network

    if isinstance(value, str):
        return value
    options = {name: option for name, option in value.items() if name != "mode"}
    if value["mode"] == "nat":
        return Network.nat()
    return Network.static(**options) if value["mode"] == "static" else Network.dhcp(**options)


def _mounts(value: list[Args]) -> Any:
    from nestlet import Mount

    return [Mount(**_keywords(mount)) for mount in value]


def _terminal(value: Args) -> Any:
    from nestlet import TerminalSize

    return TerminalSize(**value)


_CONVERTERS: dict[str, Callable[[Any], Any]] = {
    "network": _network,
    "mounts": _mounts,
    "terminal": _terminal,
}


def _keywords(args: Args) -> Args:
    """Neutral arguments as those of the SDK: durations in seconds, where zero is the default."""
    found = {}
    for name, value in args.items():
        if name.endswith("Ms"):
            if value:
                found[snake(name.removesuffix("Ms"))] = value / 1000
        else:
            found[snake(name)] = _CONVERTERS.get(name, lambda same: same)(value)
    return found


def _options(args: Args) -> Args:
    return _keywords(args.get("options", {}))


class Output:
    """The output read so far, for the one reader that waits for a text in it."""

    def __init__(self) -> None:
        self.data = bytearray()
        self._ended = False
        self._changed = asyncio.Event()

    async def read_from(self, stream: ProcessOutput) -> None:
        try:
            async for chunk in stream:
                self.data += chunk
                self._changed.set()
        finally:
            self._ended = True
            self._changed.set()

    async def wait_for(self, text: str, seconds: float = _AFTER_SECONDS) -> None:
        limit = asyncio.timeout(seconds)
        try:
            async with limit:
                while text.encode() not in self.data:
                    if self._ended:
                        raise Failure(f"stdout ended without {text!r}; output so far {self._seen}")
                    self._changed.clear()
                    await self._changed.wait()
        except TimeoutError:
            raise Failure(
                f"stdout did not contain {text!r} within {seconds:g} s; output so far {self._seen}"
            ) from None

    @property
    def _seen(self) -> str:
        return repr(self.data.decode("utf-8", "replace"))


async def _feed(process: Process, stdout: Output, items: Iterable[Args]) -> None:
    try:
        for item in items:
            if "after" in item:
                await stdout.wait_for(item["after"])
            if "stdin" in item:
                await process.stdin.write(item["stdin"])
            elif "resize" in item:
                await process.resize(_terminal(item["resize"]))
            else:
                await process.stdin.close()
    except Failure:
        process.kill()  # nobody feeds it any more, so it may never end by itself
        raise


async def _run(_client: Client, args: Args, on: Any) -> Any:
    killed = False
    stdout = Output()

    async with on.spawn(args["command"], stdin="input" in args, **_options(args)) as process:

        def kill() -> None:
            nonlocal killed
            killed = True
            process.kill()

        timer = None
        if "killAfterMs" in args:
            timer = asyncio.get_running_loop().call_later(args["killAfterMs"] / 1000, kill)
        try:
            ended, read, stderr, fed = await asyncio.gather(
                process.wait(),
                stdout.read_from(process.stdout),
                process.stderr.read(),
                _feed(process, stdout, args.get("input", ())),
                return_exceptions=True,
            )
        finally:
            if timer is not None:
                timer.cancel()
    if isinstance(ended, BaseException):
        raise ended
    if killed and ended.exit_code is None and ended.signal is None:
        return {"killed": True}
    for part in (read, stderr, fed):
        if isinstance(part, BaseException) and not killed:
            raise part
    return {
        "exitCode": ended.exit_code,
        "signal": ended.signal,
        "stdout": bytes(stdout.data),
        "stderr": stderr,
        "killed": False,
    }


async def _connect(_client: Client, args: Args, _on: Any) -> Any:
    """One HTTP request; a refused or silent endpoint is `connected: false`."""

    def get() -> Args:
        seconds = args.get("timeoutMs", 1000) / 1000
        connection = http.client.HTTPConnection(args["host"], args["port"], timeout=seconds)
        with contextlib.closing(connection):
            try:
                connection.request("GET", "/")
                response = connection.getresponse()
                body = response.read().decode("utf-8", "replace")
            except (OSError, http.client.HTTPException):
                return {"connected": False}
            return {"connected": True, "status": response.status, "body": body}

    if args["host"] is None:  # a machine that does not run reports no forward
        return {"connected": False}
    return await asyncio.to_thread(get)


async def _list_machines(client: Client, args: Args, _on: Any) -> Any:
    machines = await client.machines.list()
    return {
        "total": len(machines),
        "ordered": all(one.id < next.id for one, next in itertools.pairwise(machines)),
        "entry": next((one for one in machines if one.id == args.get("id")), None),
    }


async def _renew_lease(client: Client, args: Args, on: Any) -> Any:
    renewed = client.machines.renew_lease(args["id"]) if on is None else on.renew_lease()
    seconds = await renewed
    return {"leaseRemainingMs": None if seconds is None else seconds * 1000}


async def _workload(_client: Client, _args: Args, on: Any) -> Any:
    status = await on.workload()
    if status is None:
        return None
    return {
        "state": f"WORKLOAD_STATE_{status.state.upper()}",
        "exitCode": status.exit.exit_code if status.exit else None,
    }


def _start_workload(_client: Client, args: Args, on: Any) -> Awaitable[Any]:
    options = {"request_id": args["requestId"]} if "requestId" in args else {}
    started: Awaitable[Any] = on.start_workload(
        args.get("command", ()), image_default="command" not in args, **options
    )
    return started


def _fork(client: Client, args: Args, on: Any) -> Awaitable[Any]:
    if on is None:
        return client.machines.fork(args["source"], **_options(args))
    forked: Awaitable[Any] = on.fork(**_options(args))
    return forked


def _destroy(client: Client, args: Args, on: Any) -> Awaitable[Any]:
    if on is None:
        return client.machines.delete(args["id"])
    return _settled(lambda machine, _: machine.destroy())(client, args, on)


def _settled(run: Callable[[Any, Args], Awaitable[Any] | None]) -> Operation:
    """An operation of a machine that returns the machine, in the state the host left it."""

    async def operation(_client: Client, args: Args, on: Any) -> Any:
        done = run(on, args)
        if done is not None:
            await done
        return on

    return operation


def _build(scratch: Path) -> Operation:
    def operation(client: Client, args: Args, _on: Any) -> Awaitable[Any]:
        from nestlet import Image

        options = _keywords({name: value for name, value in args.items() if name != "plan"})
        if "dockerfile" in args:
            file = Path(tempfile.mkdtemp(prefix="build-", dir=scratch)) / "Dockerfile"
            file.write_text(args["dockerfile"], encoding="utf-8")
            return client.images.build(**{**options, "dockerfile": file})
        plan = Image.base(args["plan"]["base"])
        for step in args["plan"]["steps"]:
            [(name, value)] = step.items()
            plan = plan.copy(**value) if name == "copy" else getattr(plan, name)(value)
        return client.images.build(plan, **options)

    return operation


def _channel(socket: str) -> grpc.aio.Channel:
    import grpc

    # gRPC would send the path of the socket as the authority, which the host rejects.
    return grpc.aio.insecure_channel(
        f"unix:{socket}", options=[("grpc.default_authority", "localhost")]
    )


def _own(socket: str) -> Operation:
    async def operation(_client: Client, args: Args, _on: Any) -> Any:
        """The code the host answers an owner stream with, spelled as Go does."""
        import grpc

        from nestlet.machines.v1 import machine_pb2

        async with _channel(socket) as channel:
            own = channel.unary_stream(
                f"{_SERVICE}OwnMachine",
                request_serializer=machine_pb2.OwnMachineRequest.SerializeToString,
                response_deserializer=machine_pb2.Machine.FromString,
            )
            try:
                await own(machine_pb2.OwnMachineRequest(machine_id=args["id"])).read()
            except grpc.aio.AioRpcError as error:
                return {"code": error.code().name.title().replace("_", "")}
        return {"code": "OK"}

    return operation


def _ownership(socket: str) -> Operation:
    async def operation(_client: Client, args: Args, _on: Any) -> Any:
        from nestlet.machines.v1 import machine_pb2, workload_pb2

        async with _channel(socket) as channel:
            get = channel.unary_unary(
                f"{_SERVICE}GetMachine",
                request_serializer=machine_pb2.GetMachineRequest.SerializeToString,
                response_deserializer=machine_pb2.Machine.FromString,
            )
            machine = await get(machine_pb2.GetMachineRequest(machine_id=args["id"]))
        return {"ownershipMode": workload_pb2.OwnershipMode.Name(machine.ownership_mode)}

    return operation


def operations(socket: str, scratch: Path) -> dict[str, Operation]:
    """The operations by neutral name, for the host at `socket`; `on` is the handle of a step."""
    return {
        "negotiate": lambda client, args, on: client.capabilities(),
        "openDisk": lambda client, args, on: client.disks.open(args["id"]),
        "disks.import": lambda client, args, on: client.disks.import_file(**args),
        "start": lambda client, args, on: client.machines.start(**_keywords(args)),
        "open": lambda client, args, on: client.machines.open(args["id"]),
        "inspect": _settled(lambda machine, args: machine.refresh()),
        "refresh": _settled(lambda observer, args: observer.refresh()),
        "abandon": _settled(lambda machine, args: machine.abandon()),
        "stop": _settled(lambda machine, args: machine.stop()),
        "restart": _settled(lambda machine, args: machine.restart(**_options(args))),
        "destroy": _destroy,
        "run": _run,
        "exec": lambda client, args, on: on.exec(args["command"], **_options(args)),
        "connect": _connect,
        "files.read": lambda client, args, on: on.files.read(args["path"], **_options(args)),
        "files.write": lambda client, args, on: on.files.write(
            args["path"], args["data"], **_options(args)
        ),
        "seal": lambda client, args, on: on.seal(args["diskId"]),
        "fork": _fork,
        "snapshot": lambda client, args, on: on.snapshot(args["name"], **_options(args)),
        "commit": lambda client, args, on: on.commit(args["tag"]),
        "machines.list": _list_machines,
        "machines.renewLease": _renew_lease,
        "machines.own": _own(socket),
        "machines.ownership": _ownership(socket),
        "machines.startWorkload": _start_workload,
        "machines.workload": _workload,
        "listSnapshots": lambda client, args, on: client.snapshots.list(),
        "openSnapshot": lambda client, args, on: client.snapshots.open(args["snapshot"]),
        "removeSnapshot": lambda client, args, on: client.snapshots.remove(args["snapshot"]),
        "restore": lambda client, args, on: client.machines.restore(
            args["snapshot"], **_options(args)
        ),
        "createVolume": lambda client, args, on: client.volumes.create(**args),
        "openVolume": lambda client, args, on: client.volumes.open(args["volume"]),
        "removeVolume": lambda client, args, on: client.volumes.remove(args["volume"]),
        "images.load": lambda client, args, on: client.images.load(**args),
        "images.save": lambda client, args, on: client.images.save(args["image"], args["path"]),
        "images.list": lambda client, args, on: client.images.list(),
        "images.inspect": lambda client, args, on: client.images.inspect(args["image"]),
        "images.tag": lambda client, args, on: client.images.tag(args["image"], args["tag"]),
        "images.remove": lambda client, args, on: client.images.remove(args["image"]),
        "images.pull": lambda client, args, on: client.images.pull(**args),
        "images.prune": lambda client, args, on: client.images.prune(),
        "buildImage": _build(scratch),
    }
