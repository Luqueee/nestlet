"""The few `asyncio` pieces the rest of the package shares."""

from __future__ import annotations

import asyncio
from collections.abc import AsyncIterator, Coroutine, Generator, Iterator
from types import TracebackType
from typing import Any, Generic, Self, TypeVar

from google.protobuf.message import Message

T = TypeVar("T")
M = TypeVar("M", bound=Message)

_BATCH_BYTES = 1 << 20
_BATCH_PARTS = 256


async def finish(work: Coroutine[Any, Any, T]) -> T:
    """Runs `work` to its end even if the caller is cancelled, then lets the cancellation go on."""
    return await join(asyncio.create_task(work))


async def join(task: asyncio.Task[T]) -> T:
    """Waits for a task that others may wait for too, as `finish` does."""
    cancelled: asyncio.CancelledError | None = None
    while not task.done():
        try:
            await asyncio.wait([task])
        except asyncio.CancelledError as error:
            cancelled = error
    if cancelled is not None:
        if not task.cancelled() and (failure := task.exception()) is not None:
            raise cancelled from failure
        raise cancelled
    return task.result()


async def in_thread(parts: Iterator[M]) -> AsyncIterator[M]:
    """Pulls the messages of `parts`, which reads files, in a thread, a batch at a time."""
    while batch := await finish(asyncio.to_thread(_take, parts)):
        for part in batch:
            yield part


def _take(parts: Iterator[M]) -> list[M]:
    batch: list[M] = []
    size = 0
    for part in parts:
        batch.append(part)
        size += part.ByteSize()
        if size >= _BATCH_BYTES or len(batch) == _BATCH_PARTS:
            break
    return batch


class Resource:
    """Something that ends with an `async with` block."""

    __slots__ = ()

    async def _end(self) -> None:
        raise NotImplementedError

    async def __aenter__(self) -> Self:
        return self

    async def __aexit__(
        self,
        kind: type[BaseException] | None,
        error: BaseException | None,
        trace: TracebackType | None,
    ) -> None:
        try:
            await finish(self._end())
        except Exception as failure:
            if error is None:
                raise
            if not isinstance(error, Exception):  # a cancellation has to stay one
                raise error from failure
            raise ExceptionGroup(
                "the block failed, and so did releasing its resource", [error, failure]
            ) from None


R = TypeVar("R", bound=Resource)


class Pending(Generic[R]):
    """Something on its way.

    `async with` releases it at the end of the block; `await` leaves that to the caller.
    """

    __slots__ = ("_resource", "_start")

    def __init__(self, start: Coroutine[Any, Any, R]) -> None:
        self._start = start
        self._resource: R | None = None

    def __await__(self) -> Generator[Any, None, R]:
        return self._start.__await__()

    async def __aenter__(self) -> R:
        self._resource = await self._start
        return await self._resource.__aenter__()

    async def __aexit__(
        self,
        kind: type[BaseException] | None,
        error: BaseException | None,
        trace: TracebackType | None,
    ) -> None:
        if self._resource is not None:
            await self._resource.__aexit__(kind, error, trace)
