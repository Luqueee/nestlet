"""What the parts of one client share: its connection, the calls on it and the machines it owns."""

from __future__ import annotations

import asyncio
import os
import uuid
from collections.abc import AsyncIterator, Awaitable, Callable, Coroutine, Generator, Iterator
from contextlib import asynccontextmanager, closing, contextmanager
from functools import partial
from typing import Any, Protocol, TypeVar

from google.protobuf.message import DecodeError, Message

from ._aio import in_thread, join
from ._errors import (
    DEADLINE_EXCEEDED,
    NestletError,
    OperationError,
    RpcError,
    closed,
    failure,
    invalid_reply,
    refused,
)
from ._facade.capabilities import HostCapabilities, to_host_capabilities
from ._facade.errors_reasons import ErrorKind
from .machines.v1.capabilities_pb2 import (
    NegotiateCapabilitiesRequest,
    NegotiateCapabilitiesResponse,
)

T = TypeVar("T")
R = TypeVar("R", bound=Message)

UNARY, CLIENT_STREAM, SERVER_STREAM, BIDI_STREAM = range(4)
CLOSE_SECONDS = 30
"""How long closing a client waits for the machines it destroys."""


class Stream(Protocol):
    """One call, of any kind: a unary one sends and receives a single message."""

    async def send(self, message: bytes) -> bool:
        """False once the call has ended; `recv` then gives its status."""

    async def finish(self) -> None:
        """Ends the input."""

    async def recv(self) -> bytes | None:
        """The next message, or None at the end of a call that succeeded."""

    def close(self, error: NestletError | None = None) -> None:
        """Cancels what is left of the call and frees it. A `recv` in progress raises `error`."""


class Transport(Protocol):
    embedded: bool

    async def open(self) -> None: ...

    def call(self, method: str, mode: int) -> Stream: ...

    def import_disk(self, fd: int, id: str, role: str) -> Stream: ...

    async def close(self) -> None: ...


class Owned(Protocol):
    async def delete(self) -> None: ...


@contextmanager
def operation(name: str) -> Iterator[None]:
    """Gives the failures of the calls inside their public form."""
    try:
        yield
    except RpcError as error:
        raise failure(name, error) from None


async def replayed(name: str, send: Callable[[], Awaitable[T]]) -> T:
    """Sends once more after a lost connection: the request id makes the second a replay."""
    try:
        with operation(name):
            return await send()
    except OperationError as error:
        if error.kind is not ErrorKind.UNAVAILABLE:
            raise
    with operation(name):
        return await send()


async def collected(page: Callable[[str], Awaitable[tuple[list[T], str]]]) -> list[T]:
    """Every item of a list: `page` gives those at a token and the token of the next ones."""
    items: list[T] = []
    seen: set[str] = set()
    token = ""
    while True:
        found, token = await page(token)
        items += found
        if not token:
            return items
        if token in seen:
            raise invalid_reply("page token")
        seen.add(token)


def request_id() -> str:
    return str(uuid.uuid4())


async def received(stream: Stream, reply: type[R]) -> AsyncIterator[R]:
    while (data := await stream.recv()) is not None:
        yield _parsed(data, reply)


def _parsed(data: bytes, reply: type[R]) -> R:
    try:
        return reply.FromString(data)
    except DecodeError:
        raise invalid_reply(reply.DESCRIPTOR.name) from None


async def _response(stream: Stream, reply: type[R]) -> R:
    data = await stream.recv()
    if data is None or await stream.recv() is not None:
        raise invalid_reply(reply.DESCRIPTOR.name)
    return _parsed(data, reply)


class Session:
    def __init__(self, transport: Transport) -> None:
        self._transport = transport
        self._opening: asyncio.Task[None] | None = None
        self._closing: asyncio.Task[None] | None = None
        self._loop: asyncio.AbstractEventLoop | None = None
        self._pid = 0
        self._streams: set[Stream] = set()
        self._releasing: set[Stream] = set()
        self._tasks: set[asyncio.Task[Any]] = set()
        self._capabilities: HostCapabilities | None = None
        self.live: set[Owned] = set()

    @property
    def embedded(self) -> bool:
        return self._transport.embedded

    def check(self, *, releasing: bool = False) -> None:
        """Refuses a client that is closed, but for what `close` itself still has to release."""
        self._check_owner()
        if self._closing is not None and (self._closing.done() or not releasing):
            raise closed()

    def _check_owner(self) -> None:
        if self._loop is None:
            return
        if self._pid != os.getpid():
            raise NestletError(
                "this client was opened before the process forked; connect a new one here"
            )
        if self._loop is not asyncio.get_running_loop():
            raise NestletError("this client belongs to another event loop; connect a new one")

    async def _open(self, releasing: bool) -> None:
        self.check(releasing=releasing)
        self._loop, self._pid = asyncio.get_running_loop(), os.getpid()
        opening = self._opening
        if opening is None or (opening.done() and (opening.cancelled() or opening.exception())):
            opening = self._opening = asyncio.create_task(self._transport.open())
            # Its failure is every waiter's; without one left, it is nobody's.
            opening.add_done_callback(lambda task: task.cancelled() or task.exception())
        await asyncio.shield(opening)
        self.check(releasing=releasing)

    @asynccontextmanager
    async def _call(
        self,
        start: Callable[[], Stream],
        timeout: float | None,
        *,
        releasing: bool = False,
    ) -> AsyncIterator[Stream]:
        await self._open(releasing)
        stream = start()
        streams = self._releasing if releasing else self._streams
        streams.add(stream)
        try:
            async with asyncio.timeout(timeout):
                yield stream
        except TimeoutError:
            raise RpcError(DEADLINE_EXCEEDED, "deadline exceeded") from None
        finally:
            streams.discard(stream)
            stream.close()

    async def unary(
        self,
        method: str,
        request: Message,
        reply: type[R],
        timeout: float,
        *,
        releasing: bool = False,
    ) -> R:
        start = partial(self._transport.call, method, UNARY)
        async with self._call(start, timeout, releasing=releasing) as stream:
            if await stream.send(request.SerializeToString()):
                await stream.finish()
            return await _response(stream, reply)

    async def upload(
        self,
        method: str,
        requests: Generator[Message, None, None],
        reply: type[R],
        timeout: float,
    ) -> R:
        """Sends what `requests` reads from files; it runs in a thread."""
        start = partial(self._transport.call, method, CLIENT_STREAM)
        with closing(requests):
            async with self._call(start, timeout) as stream:
                async for request in in_thread(requests):
                    if not await stream.send(request.SerializeToString()):
                        break
                else:
                    await stream.finish()
                return await _response(stream, reply)

    @asynccontextmanager
    async def download(
        self, method: str, request: Message, reply: type[R], timeout: float | None
    ) -> AsyncIterator[AsyncIterator[R]]:
        async with self._call(
            partial(self._transport.call, method, SERVER_STREAM), timeout
        ) as stream:
            if await stream.send(request.SerializeToString()):
                await stream.finish()
            yield received(stream, reply)

    async def duplex(self, method: str) -> Stream:
        """A call without a deadline, which ends with `release`."""
        await self._open(False)
        stream = self._transport.call(method, BIDI_STREAM)
        self._streams.add(stream)
        return stream

    def release(self, stream: Stream, error: NestletError | None = None) -> None:
        self._streams.discard(stream)
        stream.close(error)

    async def import_disk(self, fd: int, id: str, role: str, reply: type[R]) -> R:
        start = partial(self._transport.import_disk, fd, id, role)
        async with self._call(start, None) as stream:
            return await _response(stream, reply)

    def background(self, work: Coroutine[Any, Any, T]) -> asyncio.Task[T]:
        """Runs `work` until it ends or the client closes."""
        task = asyncio.create_task(work)
        self._tasks.add(task)
        task.add_done_callback(self._tasks.discard)
        return task

    async def capabilities(self) -> HostCapabilities:
        if self._capabilities is None:
            with operation("capabilities"):
                reply = await self.unary(
                    "NegotiateCapabilities",
                    NegotiateCapabilitiesRequest(),
                    NegotiateCapabilitiesResponse,
                    5,
                )
            self._capabilities = to_host_capabilities(reply)
        else:
            self.check()
        return self._capabilities

    async def require(
        self,
        name: str,
        capability: str,
        kind: ErrorKind = ErrorKind.FAILED_PRECONDITION,
    ) -> HostCapabilities:
        """Refuses an operation the host said it does not offer, before anything is sent."""
        capabilities = await self.capabilities()
        if not getattr(capabilities, capability):
            raise refused(name, kind)
        return capabilities

    async def close(self) -> None:
        self._check_owner()
        if self._closing is None:
            self._closing = asyncio.create_task(self._close())
        await join(self._closing)

    async def _close(self) -> None:
        for stream in list(self._streams):
            stream.close(closed())
        tasks = list(self._tasks)
        for task in tasks:
            task.cancel()
        await asyncio.gather(*tasks, return_exceptions=True)
        deletes = [asyncio.create_task(machine.delete()) for machine in self.live]
        if deletes and (await asyncio.wait(deletes, timeout=CLOSE_SECONDS))[1]:
            for stream in list(self._releasing):  # closing the engine or connection ends the rest
                stream.close(NestletError("the host did not destroy the machine in time"))
        results = await asyncio.gather(*deletes, return_exceptions=True)
        failures = [result for result in results if isinstance(result, Exception)]
        if self._opening is not None:
            await asyncio.wait([self._opening])
            try:
                await self._transport.close()
            except Exception as error:
                failures.append(error)
        if len(failures) == 1:
            raise failures[0]
        if failures:
            raise ExceptionGroup("closing the client failed", failures)
