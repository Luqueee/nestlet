"""The transport of the engine that runs inside this process."""

from __future__ import annotations

import asyncio
import platform
import sys
from collections.abc import Callable
from functools import cache
from pathlib import Path
from typing import Any

from . import _engine_pin as pin
from ._errors import EngineError, NestletError, closed
from ._native import OK, WOULD_BLOCK, Call, Runtime, load

ENGINE = Path(__file__).with_name("_engine")

_library = cache(load)


class EmbeddedTransport:
    embedded = True

    def __init__(self, data_dir: str, image_cache_limit: int, bridges: tuple[str, ...]) -> None:
        """An empty directory and a zero limit select the engine's defaults."""
        self._data_dir = data_dir
        self._image_cache_limit = image_cache_limit
        self._bridges = bridges
        self._runtime: Runtime | None = None

    async def open(self) -> None:
        await asyncio.to_thread(self._start)

    def _start(self) -> None:
        if sys.platform != "linux" or platform.machine() != "x86_64":
            raise EngineError(
                "the embedded engine needs Linux x86-64; "
                "on macOS run `nestlet daemon install` and pass the socket it prints as "
                "socket_path or NESTLET_SOCKET"
            )
        if not pin.LIBRARY_SHA256 or not ENGINE.is_dir():
            raise EngineError(
                "this installation of nestlet has no embedded engine, which needs glibc 2.28 or "
                "later; use socket_path or NESTLET_SOCKET to connect to a running host"
            )
        self._runtime = Runtime.open(
            _library(str(ENGINE / "lib" / "libnestlet_ffi.so"), pin.LIBRARY_SHA256),
            str(ENGINE),
            pin.VERSION,
            pin.MANIFEST_SHA256,
            data_dir=self._data_dir,
            image_cache_limit=self._image_cache_limit,
            bridges=self._bridges,
        )

    def _opened(self) -> Runtime:
        if self._runtime is None:
            raise closed()
        return self._runtime

    def call(self, method: str, mode: int) -> EmbeddedStream:
        return EmbeddedStream(self._opened().call(method, mode))

    def import_disk(self, fd: int, id: str, role: str) -> EmbeddedStream:
        return EmbeddedStream(self._opened().import_disk(fd, id, role))

    async def close(self) -> None:
        runtime, self._runtime = self._runtime, None
        if runtime is not None:
            await asyncio.to_thread(runtime.close)


class EmbeddedStream:
    """A call of the engine. Used and freed only on the thread of its event loop."""

    def __init__(self, call: Call) -> None:
        self._call: Call | None = call
        self._loop = asyncio.get_running_loop()
        self._waiting: dict[int, asyncio.Future[None]] = {}
        self._error: NestletError | None = None

    async def send(self, message: bytes) -> bool:
        return await self._input(lambda call: call.send(message))

    async def finish(self) -> None:
        await self._input(Call.finish)

    async def _input(self, attempt: Callable[[Call], int]) -> bool:
        while (result := attempt(call := self._live())) == WOULD_BLOCK:
            await self._ready(call.write_fd)
        return result == OK

    async def recv(self) -> bytes | None:
        while (result := (call := self._live()).recv()) is None:
            await self._ready(call.read_fd)
        if isinstance(result, bytes):
            return result
        if result.code:
            raise result
        return None

    def _live(self) -> Call:
        if self._call is None:
            raise self._error or closed()
        return self._call

    async def _ready(self, fd: int) -> None:
        """Waits for one of the call's descriptors, which are never read."""
        ready = self._waiting[fd] = self._loop.create_future()
        self._loop.add_reader(fd, _wake, ready)
        try:
            await ready
        finally:
            if self._waiting.pop(fd, None) is not None:
                self._loop.remove_reader(fd)

    def close(self, error: NestletError | None = None) -> None:
        if self._call is None:
            return
        # The descriptors close with the call, so nothing may still watch them.
        for fd, ready in self._waiting.items():
            self._loop.remove_reader(fd)
            _wake(ready)
        self._waiting.clear()
        self._error = error
        self._call.cancel()
        self._call.free()
        self._call = None


def _wake(ready: asyncio.Future[Any]) -> None:
    if not ready.done():
        ready.set_result(None)
