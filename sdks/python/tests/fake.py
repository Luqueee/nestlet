"""A host whose replies a test decides, on a real Unix socket."""

from __future__ import annotations

import asyncio
import shutil
import tempfile
import unittest
from collections.abc import AsyncIterator, Callable
from functools import partial
from pathlib import Path
from typing import Any

import grpc.aio
from google.protobuf.message import Message
from google.protobuf.message_factory import GetMessageClass
from google.rpc import error_details_pb2, status_pb2

import nestlet
from nestlet.machines.v1 import (
    capabilities_pb2,
    image_pb2,
    machine_pb2,
    machines_pb2,
    network_pb2,
    process_pb2,
)

Requests = AsyncIterator[Any]
Handler = Callable[[Requests, Any], AsyncIterator[Message]]

_METHODS = machines_pb2.DESCRIPTOR.services_by_name["MachinesService"].methods_by_name
IMAGE = nestlet.Image.base("alpine")


def machine(
    state: machine_pb2.MachineState = machine_pb2.MACHINE_STATE_RUNNING, **fields: Any
) -> machine_pb2.Machine:
    return machine_pb2.Machine(**{"machine_id": "m1", "state": state, **fields})


def network(
    state: network_pb2.NetworkStatus.State, seconds: int = 0, address: str = ""
) -> network_pb2.NetworkStatus:
    status = network_pb2.NetworkStatus(
        state=state, mode="nat", mac="52:54:00:00:00:01", address=address
    )
    if seconds:
        status.observe_time.FromSeconds(seconds)
    return status


async def fail(
    context: Any, code: grpc.StatusCode, message: str = "", reason: str = "", **metadata: str
) -> None:
    """Ends the call as the real host does, with the reason in its status details."""
    status = status_pb2.Status(code=code.value[0], message=message)
    if reason:
        info = error_details_pb2.ErrorInfo(reason=reason, domain="nestlet", metadata=metadata)
        status.details.add().Pack(info)
    details = (("grpc-status-details-bin", status.SerializeToString()),)
    await context.abort(code, message, details)


def reply(message: Message) -> Handler:
    async def handler(requests: Requests, context: Any) -> AsyncIterator[Message]:
        async for _ in requests:
            pass
        yield message

    return handler


async def forever(requests: Requests, context: Any) -> AsyncIterator[Message]:
    await asyncio.Event().wait()
    yield machine()


class FakeHost(grpc.GenericRpcHandler):
    def __init__(self) -> None:
        self.on: dict[str, Handler] = {
            "NegotiateCapabilities": reply(
                capabilities_pb2.NegotiateCapabilitiesResponse(
                    system_disks=True,
                    live_disk_capture=True,
                    memory_checkpoint=True,
                    volumes=True,
                    images=True,
                    host_id="h1",
                    files=True,
                    max_file_bytes=1 << 26,
                    build=True,
                    max_context_bytes=1 << 26,
                    commit=True,
                    machine_process=True,
                    disk_snapshots=True,
                )
            ),
            "CreateMachine": reply(machine()),
            "GetMachine": reply(machine()),
            "OwnMachine": forever,
            "DeleteMachine": reply(machine(machine_pb2.MACHINE_STATE_DESTROYED)),
        }
        self.calls: list[tuple[str, list[Any]]] = []
        """Every call that began, with the messages it sent."""
        self.cancelled: list[str] = []

    def service(self, details: grpc.HandlerCallDetails) -> grpc.RpcMethodHandler[Any, Any]:
        method = details.method.rsplit("/", 1)[1]
        return grpc.stream_stream_rpc_method_handler(partial(self._serve, method))

    async def _serve(
        self, method: str, incoming: AsyncIterator[bytes], context: Any
    ) -> AsyncIterator[bytes]:
        kind = GetMessageClass(_METHODS[method].input_type)
        sent: list[Any] = []
        self.calls.append((method, sent))

        async def requests() -> AsyncIterator[Any]:
            async for data in incoming:
                sent.append(kind.FromString(data))
                yield sent[-1]

        try:
            async for message in self.on[method](requests(), context):
                yield message.SerializeToString()
        except asyncio.CancelledError:
            self.cancelled.append(method)
            raise

    def methods(self) -> list[str]:
        return [method for method, _ in self.calls if method != "NegotiateCapabilities"]

    def sent(self, method: str) -> list[Any]:
        """The first message of every call of `method`."""
        return [messages[0] for name, messages in self.calls if name == method]


class HostCase(unittest.IsolatedAsyncioTestCase):
    """A client connected to a `FakeHost`."""

    async def asyncSetUp(self) -> None:
        self.directory = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.directory)
        self.host = FakeHost()
        server = grpc.aio.server()
        server.add_generic_rpc_handlers((self.host,))
        server.add_insecure_port(f"unix:{self.directory}/host.sock")
        await server.start()
        self.addAsyncCleanup(server.stop, None)
        self.client = nestlet.connect(socket_path=self.directory / "host.sock")
        self.addAsyncCleanup(self.client.close)

    async def until(self, condition: Callable[[], object]) -> None:
        async with asyncio.timeout(5):
            while not condition():
                await asyncio.sleep(0.001)

    async def process(
        self,
        *replies: process_pb2.RunMachineProcessResponse,
        then: Handler | None = None,
        **options: Any,
    ) -> nestlet.Process:
        """A process that starts, sends `replies` and goes on as `then`."""

        async def run(requests: Requests, context: Any) -> AsyncIterator[Message]:
            await anext(requests)
            yield process_pb2.RunMachineProcessResponse(started=True)
            for item in replies:
                yield item
            if then is not None:
                async for following in then(requests, context):
                    yield following

        self.host.on["RunMachineProcess"] = run
        owned = await self.client.machines.start(image="alpine")
        return await owned.spawn(["program"], **options)


def image(tag: str = "alpine:latest") -> image_pb2.Image:
    message = image_pb2.Image(
        host_id="h1", digest="sha256:" + "a" * 64, tags=[tag], os="linux", architecture="amd64"
    )
    message.create_time.FromSeconds(1)
    return message
