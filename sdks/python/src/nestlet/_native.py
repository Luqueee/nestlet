"""The C ABI of the engine (`crates/nestlet-ffi/include/nestlet.h`), through `ctypes`.

A wrong declaration here corrupts memory instead of failing to compile, so every one of them is in
this file. Nothing here waits, except `load`, `open` and `close`, which callers run in a thread.
`ctypes` releases the GIL during a call.
"""

from __future__ import annotations

import ctypes
import hashlib
import os
from ctypes import (
    POINTER,
    Structure,
    byref,
    c_char_p,
    c_int,
    c_int32,
    c_size_t,
    c_uint8,
    c_uint32,
    c_uint64,
    c_void_p,
)
from typing import Any

from ._errors import EngineError, RpcError

ABI_VERSION = 2
ENGINE_LIMIT = 2 << 30

OK, WOULD_BLOCK, TERMINAL, INVALID_ARGUMENT, INTERNAL, INCOMPATIBLE = range(6)


class Bytes(Structure):
    _fields_ = (("data", c_char_p), ("len", c_size_t))

    def __init__(self, value: bytes) -> None:
        super().__init__(value, len(value))


class Buffer(Structure):
    _fields_ = (("data", POINTER(c_uint8)), ("len", c_size_t))

    data: Any
    len: int

    def copy(self) -> bytes:
        return ctypes.string_at(self.data, self.len) if self.len else b""


class Status(Structure):
    _fields_ = (("code", c_int32), ("message", Buffer), ("details", Buffer))

    code: int
    message: Buffer
    details: Buffer


FUNCTIONS: dict[str, tuple[Any, tuple[Any, ...]]] = {
    "nestlet_abi_version_v1": (c_uint32, ()),
    "nestlet_buffer_free_v1": (None, (Buffer,)),
    "nestlet_status_free_v1": (None, (Status,)),
    "nestlet_runtime_open_dir_v1": (
        c_int,
        (
            c_uint32,
            Bytes,
            Bytes,
            c_char_p,
            c_uint64,
            Bytes,
            c_uint64,
            POINTER(c_void_p),
            POINTER(Status),
        ),
    ),
    "nestlet_runtime_open_dir_bridges_v1": (
        c_int,
        (
            c_uint32,
            Bytes,
            Bytes,
            c_char_p,
            c_uint64,
            Bytes,
            c_uint64,
            Bytes,
            POINTER(c_void_p),
            POINTER(Status),
        ),
    ),
    "nestlet_runtime_close_v1": (c_int, (c_void_p, POINTER(Status))),
    "nestlet_runtime_free_v1": (None, (c_void_p,)),
    "nestlet_call_start_v1": (c_int, (c_void_p, Bytes, c_int, POINTER(c_void_p))),
    "nestlet_call_import_disk_v1": (c_int, (c_void_p, c_int, Bytes, Bytes, POINTER(c_void_p))),
    "nestlet_call_send_v1": (c_int, (c_void_p, Bytes)),
    "nestlet_call_finish_input_v1": (c_int, (c_void_p,)),
    "nestlet_call_read_fd_v1": (c_int, (c_void_p,)),
    "nestlet_call_write_fd_v1": (c_int, (c_void_p,)),
    "nestlet_call_recv_v1": (c_int, (c_void_p, POINTER(Buffer), POINTER(Status))),
    "nestlet_call_cancel_v1": (c_int, (c_void_p,)),
    "nestlet_call_free_v1": (None, (c_void_p,)),
}
"""Every function of the header but `nestlet_runtime_open_fds_v1`, which this package never uses."""


def load(path: str, sha256: str) -> Any:
    """Loads the library at `path` if it is the pinned one, by the descriptor it was read from."""
    try:
        file = open(  # noqa: SIM115
            path, "rb", opener=lambda name, flags: os.open(name, flags | os.O_NOFOLLOW)
        )
    except OSError as error:
        raise EngineError(f"cannot open the engine library: {error}") from error
    with file:
        if hashlib.file_digest(file, "sha256").hexdigest() != sha256:
            raise EngineError("the engine library was modified; reinstall nestlet")
        try:
            library = ctypes.CDLL(f"/proc/self/fd/{file.fileno()}")
        except OSError as error:
            raise EngineError(f"cannot load the engine library: {error}") from error
    for name, (result, arguments) in FUNCTIONS.items():
        try:
            function = getattr(library, name)
        except AttributeError:
            if name == "nestlet_runtime_open_dir_bridges_v1":
                continue
            raise EngineError(f"the engine library has no {name}") from None
        function.restype, function.argtypes = result, arguments
    version = library.nestlet_abi_version_v1()
    if version != ABI_VERSION:
        raise EngineError(f"the engine library has ABI {version}, this package needs {ABI_VERSION}")
    return library


class Runtime:
    """An open engine. `close` must come after every call of it was freed."""

    def __init__(self, library: Any, handle: c_void_p) -> None:
        self._library = library
        self._handle = handle

    @classmethod
    def open(
        cls,
        library: Any,
        engine: str,
        version: str,
        manifest_sha256: str,
        *,
        data_dir: str = "",
        image_cache_limit: int = 0,
        bridges: tuple[str, ...] = (),
    ) -> Runtime:
        handle, status = c_void_p(), Status()
        if bridges:
            try:
                open_dir = library.nestlet_runtime_open_dir_bridges_v1
            except AttributeError:
                raise EngineError("the engine library does not support embedded bridges") from None
        else:
            open_dir = library.nestlet_runtime_open_dir_v1
        args: tuple[Any, ...] = (
            ABI_VERSION,
            Bytes(os.fsencode(engine)),
            Bytes(version.encode()),
            bytes.fromhex(manifest_sha256),
            ENGINE_LIMIT,
            Bytes(os.fsencode(data_dir)),
            image_cache_limit,
        )
        if bridges:
            args += (Bytes(",".join(bridges).encode("ascii")),)
        result = open_dir(*args, byref(handle), byref(status))
        _, message, _ = _take(library, status)
        if result != OK:
            raise EngineError(
                f"cannot start the embedded engine: {message or f'ABI result {result}'}"
            )
        return cls(library, handle)

    def call(self, method: str, mode: int) -> Call:
        """Starts an RPC. The ABI's modes are 0 to 3: unary, client, server and both streams."""
        handle = c_void_p()
        result = self._library.nestlet_call_start_v1(
            self._handle, Bytes(method.encode()), mode, byref(handle)
        )
        return self._started(result, handle)

    def import_disk(self, fd: int, id: str, role: str) -> Call:
        handle = c_void_p()
        result = self._library.nestlet_call_import_disk_v1(
            self._handle, fd, Bytes(id.encode()), Bytes(role.encode()), byref(handle)
        )
        return self._started(result, handle)

    def _started(self, result: int, handle: c_void_p) -> Call:
        if result != OK:
            raise _unexpected(result)
        return Call(self._library, handle)

    def close(self) -> None:
        status = Status()
        result = self._library.nestlet_runtime_close_v1(self._handle, byref(status))
        _, message, _ = _take(self._library, status)
        self._library.nestlet_runtime_free_v1(self._handle)
        if result != OK:
            raise EngineError(
                f"the embedded engine did not close: {message or f'ABI result {result}'}"
            )


class Call:
    """One RPC. Every method but `free` may be repeated; none may race `free`."""

    def __init__(self, library: Any, handle: c_void_p) -> None:
        self._library = library
        self._handle = handle
        self.read_fd: int = library.nestlet_call_read_fd_v1(handle)
        self.write_fd: int = library.nestlet_call_write_fd_v1(handle)

    def send(self, message: bytes) -> int:
        """OK, WOULD_BLOCK (wait for `write_fd`) or TERMINAL (`recv` gives the status)."""
        return _expected(self._library.nestlet_call_send_v1(self._handle, Bytes(message)))

    def finish(self) -> int:
        """Ends the input, with the results of `send`."""
        return _expected(self._library.nestlet_call_finish_input_v1(self._handle))

    def recv(self) -> bytes | RpcError | None:
        """The next message, the final status, or None: wait for `read_fd`."""
        buffer, status = Buffer(), Status()
        result = self._library.nestlet_call_recv_v1(self._handle, byref(buffer), byref(status))
        if result == OK:
            message = buffer.copy()
            self._library.nestlet_buffer_free_v1(buffer)
            return message
        code, text, details = _take(self._library, status)
        return RpcError(code, text, details) if _expected(result) == TERMINAL else None

    def cancel(self) -> None:
        self._library.nestlet_call_cancel_v1(self._handle)

    def free(self) -> None:
        self._library.nestlet_call_free_v1(self._handle)


def _expected(result: int) -> int:
    if result > TERMINAL:
        raise _unexpected(result)
    return result


def _unexpected(result: int) -> RpcError:
    return RpcError(13, f"the engine library refused a call (ABI result {result})")


def _take(library: Any, status: Status) -> tuple[int, str, bytes]:
    """Copies a status and frees the original."""
    copied = status.code, status.message.copy().decode(errors="replace"), status.details.copy()
    library.nestlet_status_free_v1(status)
    return copied
