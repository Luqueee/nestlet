"""The transport to a host in another process. The only module that imports `grpc`."""

from __future__ import annotations

import asyncio
from collections.abc import AsyncIterator, Awaitable
from contextlib import asynccontextmanager
from typing import Any, TypeVar

import grpc.aio

from ._errors import NestletError, RpcError, closed

T = TypeVar("T")

_SERVICE = "/nestlet.machines.v1.MachinesService/"


class ExternalTransport:
    embedded = False

    def __init__(self, socket_path: str) -> None:
        self._target = f"unix:{socket_path}"
        self._channel: grpc.aio.Channel | None = None

    async def open(self) -> None:
        # By default the authority is the socket path, which the host refuses.
        options = [("grpc.default_authority", "localhost")]
        self._channel = grpc.aio.insecure_channel(self._target, options=options)

    def call(self, method: str, mode: int) -> ExternalStream:
        """Every kind of call is the same on the wire: messages one way, then the other."""
        if self._channel is None:
            raise closed()
        return ExternalStream(self._channel.stream_stream(_SERVICE + method)())

    def import_disk(self, fd: int, id: str, role: str) -> ExternalStream:
        raise NotImplementedError("disks are imported only into the embedded engine")

    async def close(self) -> None:
        channel, self._channel = self._channel, None
        if channel is not None:
            await channel.close()


class ExternalStream:
    def __init__(self, call: Any) -> None:
        self._call = call
        self._closed = False
        self._error: NestletError | None = None

    async def send(self, message: bytes) -> bool:
        return await self._input(self._call.write(message))

    async def finish(self) -> None:
        await self._input(self._call.done_writing())

    async def _input(self, sending: Awaitable[None]) -> bool:
        try:
            async with self._own_cancellation():
                await sending
        except (grpc.aio.AioRpcError, asyncio.InvalidStateError):
            return False
        return True

    async def recv(self) -> bytes | None:
        try:
            async with self._own_cancellation():
                message: Any = await self._call.read()
        except grpc.aio.AioRpcError as error:
            raise _rpc_error(error) from None
        return None if message is grpc.aio.EOF else bytes(message)

    @asynccontextmanager
    async def _own_cancellation(self) -> AsyncIterator[None]:
        """`grpc` reports a call that `close` cancelled as if the waiting task had been."""
        if self._closed:
            raise self._error or closed()
        try:
            yield
        except asyncio.CancelledError:
            task = asyncio.current_task()
            if self._closed and task is not None and not task.cancelling():
                raise self._error or closed() from None
            raise

    def close(self, error: NestletError | None = None) -> None:
        if not self._closed:
            self._closed, self._error = True, error
            self._call.cancel()


def _rpc_error(error: grpc.aio.AioRpcError) -> RpcError:
    details = dict(error.trailing_metadata() or ()).get("grpc-status-details-bin", b"")
    return RpcError(
        error.code().value[0],
        error.details() or "",
        details if isinstance(details, bytes) else b"",
    )
