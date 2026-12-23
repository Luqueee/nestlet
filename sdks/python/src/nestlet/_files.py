"""Reading and writing the caller's own files, always in a thread."""

from __future__ import annotations

import asyncio
import os
import stat
import uuid
from collections.abc import AsyncIterator, Iterator
from contextlib import suppress
from typing import BinaryIO

from ._aio import finish
from ._errors import ConfigError

CHUNK_BYTES = 1 << 20


def local_path(field: str, path: str | os.PathLike[str]) -> str:
    text = os.fspath(path)
    if not isinstance(text, str) or not text or "\0" in text:
        raise ConfigError(field, "must be a non-empty path without NUL")
    return text


def open_regular(field: str, path: str, *, links: bool = False) -> BinaryIO:
    """Opens a regular file, through a link only when `links`."""
    problem = "must be an existing regular file" + ("" if links else ", not a link")
    # O_NONBLOCK keeps a FIFO from blocking the open; the check below refuses it. Windows has
    # neither of the first two flags, and translates line ends without the last one.
    flags = os.O_RDONLY | getattr(os, "O_NONBLOCK", 0) | getattr(os, "O_BINARY", 0)
    if not links:
        flags |= getattr(os, "O_NOFOLLOW", 0)
    try:
        file = open(  # noqa: SIM115
            path, "rb", buffering=0, opener=lambda name, _: os.open(name, flags)
        )
    except OSError as error:
        raise ConfigError(field, problem) from error
    if not stat.S_ISREG(os.fstat(file.fileno()).st_mode):
        file.close()
        raise ConfigError(field, problem)
    return file


def size_of(file: BinaryIO) -> int:
    return os.fstat(file.fileno()).st_size


def chunks(file: BinaryIO) -> Iterator[bytes]:
    while data := file.read(CHUNK_BYTES):
        yield data


def exact_chunks(field: str, file: BinaryIO, size: int) -> Iterator[bytes]:
    """The `size` bytes the file had; one that changed meanwhile is an error."""
    sent = 0
    for data in chunks(file):
        sent += len(data)
        if sent > size:
            break
        yield data
    if sent != size:
        raise ConfigError(field, "changed size while it was sent")


async def write_new(path: str, parts: AsyncIterator[bytes]) -> None:
    """Writes a file that appears at `path` complete or not at all, and never replaces one."""
    file = _NewFile(path)
    try:
        await finish(asyncio.to_thread(file.create))
        async for part in parts:
            await finish(asyncio.to_thread(file.write, part))
        await finish(asyncio.to_thread(file.publish))
    finally:
        await finish(asyncio.to_thread(file.discard))


class _NewFile:
    def __init__(self, path: str) -> None:
        self._path = path
        self._partial = f"{path}.partial-{uuid.uuid4()}"
        self._file: BinaryIO | None = None

    def _opened(self) -> BinaryIO:
        assert self._file is not None
        return self._file

    def create(self) -> None:
        self._file = open(  # noqa: SIM115
            self._partial, "xb", opener=lambda name, flags: os.open(name, flags, 0o600)
        )

    def write(self, data: bytes) -> None:
        self._opened().write(data)

    def publish(self) -> None:
        self._opened().flush()
        os.fsync(self._opened().fileno())
        try:
            os.link(self._partial, self._path)
        except FileExistsError:
            raise ConfigError("path", "already exists") from None

    def discard(self) -> None:
        if self._file is None:
            return
        with suppress(OSError):  # what a full disk could not take
            self._file.close()
        os.unlink(self._partial)
