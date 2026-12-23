"""Interactive processes of a machine."""

from __future__ import annotations

import asyncio
from collections import deque
from collections.abc import AsyncIterator, Mapping, Sequence
from dataclasses import dataclass

from ._aio import Resource
from ._errors import (
    FAILED_PRECONDITION,
    UNAVAILABLE,
    ConfigError,
    OperationError,
    closed,
    invalid_reply,
    refused,
)
from ._facade.errors_reasons import ErrorKind
from ._session import Session, Stream, operation, received
from ._values import environment
from .machines.v1 import process_pb2

INPUT_BYTES = 1 << 20
"""The host's limit of one input message."""
OUTPUT_BYTES = 1 << 20
"""How much output that nobody reads is held, per stream."""


@dataclass(frozen=True, slots=True)
class ProcessExit:
    """How a process ended: an exit code, a signal, or neither for one ended by `kill`."""

    exit_code: int | None
    signal: int | None


@dataclass(frozen=True, slots=True)
class TerminalSize:
    rows: int
    cols: int


def to_process_exit(exit: process_pb2.ProcessExit) -> ProcessExit:
    return ProcessExit(
        exit.code if exit.HasField("code") else None,
        exit.signal if exit.HasField("signal") else None,
    )


def arguments(argv: Sequence[str]) -> Sequence[str]:
    if isinstance(argv, (str, bytes)):
        raise ConfigError("argv", "must be a sequence of strings, not one string")
    return argv


def _terminal(size: TerminalSize) -> process_pb2.TerminalSize:
    for value in (size.rows, size.cols):
        if not isinstance(value, int) or not 1 <= value <= 65535:
            raise ConfigError("terminal", "rows and cols must be from 1 to 65535")
    return process_pb2.TerminalSize(rows=size.rows, cols=size.cols)


async def start_process(
    session: Session,
    machine_id: str,
    argv: Sequence[str],
    *,
    env: Mapping[str, str] | None,
    cwd: str | None,
    user: str | None,
    stdin: bool,
    terminal: TerminalSize | None,
    image_default: bool,
) -> Process:
    start = process_pb2.ProcessStart(
        machine_id=machine_id,
        argv=arguments(argv),
        env=environment(env),
        cwd=cwd or "",
        user=user or "",
        stdin=stdin,
        terminal=None if terminal is None else _terminal(terminal),
        image_default=image_default,
    )
    with operation("spawn"):
        await session.require("spawn", "machine_process", ErrorKind.UNSUPPORTED_CAPABILITY)
        stream = await session.duplex("RunMachineProcess")
        try:
            request = process_pb2.RunMachineProcessRequest(start=start)
            await stream.send(request.SerializeToString())
            replies = received(stream, process_pb2.RunMachineProcessResponse)
            first = await anext(replies, None)
            if first is None or not first.started:
                raise invalid_reply("process start")
        except BaseException:
            session.release(stream)
            raise
    return Process(session, stream, replies, stdin=stdin, terminal=terminal is not None)


def _over() -> OperationError:
    return refused("spawn", ErrorKind.FAILED_PRECONDITION, FAILED_PRECONDITION)


class Process(Resource):
    """A process of a running machine. It ends with its `async with` block, or by `kill`.

    Read `stdout` and `stderr` together: output that nobody reads is held up to a bound, and then
    the process waits.
    """

    def __init__(
        self,
        session: Session,
        stream: Stream,
        replies: AsyncIterator[process_pb2.RunMachineProcessResponse],
        *,
        stdin: bool,
        terminal: bool,
    ) -> None:
        self._session = session
        self._stream = stream
        self._terminal = terminal
        self._killed = False
        self._sending = asyncio.Lock()
        self._stdin = ProcessInput(self) if stdin else None
        self._stdout = ProcessOutput()
        self._stderr = ProcessOutput()
        self._running = session.background(self._relay(replies))
        self._running.add_done_callback(self._ended)

    @property
    def stdin(self) -> ProcessInput:
        """The input of a process started with `stdin=True`."""
        if self._stdin is None:
            raise ConfigError("stdin", "the process was started without stdin=True")
        return self._stdin

    @property
    def stdout(self) -> ProcessOutput:
        """What the process writes; with a terminal, its error output too."""
        return self._stdout

    @property
    def stderr(self) -> ProcessOutput:
        return self._stderr

    async def wait(self) -> ProcessExit:
        """Waits until the process ends, which it may not while its output is unread."""
        await asyncio.wait([self._running])
        if self._running.cancelled():
            if self._killed:
                return ProcessExit(None, None)
            raise closed()
        return self._running.result()

    async def resize(self, size: TerminalSize) -> None:
        """Changes the size of the terminal."""
        if not self._terminal:
            raise ConfigError("terminal", "the process has none")
        if not await self._send(process_pb2.RunMachineProcessRequest(resize=_terminal(size))):
            raise _over()

    def kill(self) -> None:
        """Ends the process at once. Does nothing once it has ended."""
        self._killed = self._running.cancel() or self._killed

    async def _end(self) -> None:
        self.kill()
        await asyncio.wait([self._running])

    async def _send(self, request: process_pb2.RunMachineProcessRequest) -> bool:
        """False once the process has ended."""
        async with self._sending:
            if self._running.done():
                return False
            with operation("spawn"):
                return await self._stream.send(request.SerializeToString())

    async def _relay(
        self, replies: AsyncIterator[process_pb2.RunMachineProcessResponse]
    ) -> ProcessExit:
        with operation("spawn"):
            async for reply in replies:
                match reply.WhichOneof("message"):
                    case "stdout":
                        await self._stdout._put(reply.stdout)
                    case "stderr" if not self._terminal:
                        await self._stderr._put(reply.stderr)
                    case "exit":
                        return to_process_exit(reply.exit)
                    case _:
                        raise invalid_reply("process")
        raise refused("spawn", ErrorKind.UNAVAILABLE, UNAVAILABLE)

    def _ended(self, running: asyncio.Task[ProcessExit]) -> None:
        error: BaseException | None = None
        if not running.cancelled():
            error = running.exception()
        elif not self._killed:
            error = closed()
        self._stdout._finish(error)
        self._stderr._finish(error)
        self._session.release(self._stream, _over())


class ProcessInput:
    """The standard input of a process."""

    def __init__(self, process: Process) -> None:
        self._process = process
        self._closed = False

    async def write(self, data: bytes | str) -> None:
        """Sends `data`, text as UTF-8, waiting while the process does not read it."""
        content = memoryview(data.encode() if isinstance(data, str) else data)
        for start in range(0, len(content), INPUT_BYTES):
            part = bytes(content[start : start + INPUT_BYTES])
            request = process_pb2.RunMachineProcessRequest(stdin=part)
            if self._closed or not await self._process._send(request):
                raise _over()

    async def close(self) -> None:
        """Ends the input. Does nothing once the process has ended."""
        if not self._closed:
            self._closed = True
            await self._process._send(process_pb2.RunMachineProcessRequest(eof=True))


class ProcessOutput:
    """An output of a process: iterate over it for the parts as they come, or `read` it all."""

    def __init__(self) -> None:
        self._parts: deque[bytes] = deque()
        self._size = 0
        self._over = False
        self._error: BaseException | None = None
        self._news = asyncio.Event()
        self._room = asyncio.Event()

    async def read(self) -> bytes:
        """Everything until the end."""
        return b"".join([part async for part in self])

    def __aiter__(self) -> ProcessOutput:
        return self

    async def __anext__(self) -> bytes:
        while not self._parts:
            if self._over:
                raise self._error or StopAsyncIteration
            self._news.clear()
            await self._news.wait()
        part = self._parts.popleft()
        self._size -= len(part)
        self._room.set()
        return part

    async def _put(self, part: bytes) -> None:
        while self._size >= OUTPUT_BYTES:
            self._room.clear()
            await self._room.wait()
        if part:
            self._parts.append(part)
            self._size += len(part)
            self._news.set()

    def _finish(self, error: BaseException | None) -> None:
        self._over, self._error = True, error
        self._news.set()
