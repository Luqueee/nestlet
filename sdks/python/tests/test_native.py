"""The declarations of the C ABI, and what is refused before any of it is called."""

from __future__ import annotations

import ctypes
import hashlib
import os
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from typing import Any
from unittest import mock

from nestlet import EngineError, _native
from nestlet import _engine_pin as pin
from nestlet._embedded import ENGINE

HEADER = Path(__file__).parents[3] / "crates/nestlet-ffi/include/nestlet.h"
NEVER_USED = "nestlet_runtime_open_fds_v1"

_TYPES = {
    "void": None,
    "int": ctypes.c_int,
    "int32_t": ctypes.c_int32,
    "uint32_t": ctypes.c_uint32,
    "uint64_t": ctypes.c_uint64,
    "size_t": ctypes.c_size_t,
    "nestlet_bytes_v1": _native.Bytes,
    "nestlet_buffer_v1": _native.Buffer,
    "nestlet_status_v1": _native.Status,
    "nestlet_runtime_v1": ctypes.c_void_p,
    "nestlet_call_v1": ctypes.c_void_p,
}


def ctype(declared: str) -> Any:
    """The `ctypes` type of a C type, where a handle is an opaque pointer."""
    name = declared.replace("const ", "").rstrip("* ")
    pointers = declared.count("*")
    if name == "uint8_t":
        return ctypes.c_char_p
    kind: Any = _TYPES[name]
    if kind is ctypes.c_void_p:
        pointers -= 1
    return ctypes.POINTER(kind) if pointers else kind


class Declarations(unittest.TestCase):
    def setUp(self) -> None:
        self.header = re.sub(r"/\*.*?\*/", "", HEADER.read_text(), flags=re.S)

    def test_functions(self) -> None:
        found = {}
        for result, name, inside in re.findall(
            r"^(\w+) (nestlet_\w+_v1)\(([^)]*)\);", self.header, flags=re.M
        ):
            if name == NEVER_USED:
                continue
            arguments = [] if inside == "void" else re.split(r",\s*", inside)
            types = tuple(ctype(re.sub(r"\w+$", "", argument).strip()) for argument in arguments)
            found[name] = (ctype(result), types)
        self.assertEqual(found, _native.FUNCTIONS)

    def test_structures(self) -> None:
        for name in ("nestlet_bytes_v1", "nestlet_buffer_v1", "nestlet_status_v1"):
            structure: Any = _TYPES[name]
            body = re.search(rf"typedef struct[^{{;]*\{{([^}}]*)\}} {name};", self.header)
            assert body is not None, name
            fields = re.findall(r"([\w ]+?[ *]+)(\w+);", body[1])
            self.assertEqual([field for _, field in fields], [f[0] for f in structure._fields_])
            size = sum(ctypes.sizeof(ctype(kind.strip())) for kind, _ in fields)
            self.assertLessEqual(size, ctypes.sizeof(structure))

    def test_constants(self) -> None:
        self.assertIn(f"#define NESTLET_ABI_VERSION {_native.ABI_VERSION}\n", self.header)
        values = {
            name: int(value) for name, value in re.findall(r"NESTLET_(\w+) = (\d)", self.header)
        }
        for name in ("OK", "WOULD_BLOCK", "TERMINAL"):
            self.assertEqual(values[name], getattr(_native, name))
        modes = [
            values[name] for name in ("UNARY", "CLIENT_STREAM", "SERVER_STREAM", "BIDI_STREAM")
        ]
        self.assertEqual(modes, [0, 1, 2, 3])


class BridgeOpening(unittest.TestCase):
    def test_old_and_new_entry_points(self) -> None:
        library = mock.Mock()
        library.nestlet_runtime_open_dir_v1.return_value = _native.OK
        library.nestlet_runtime_open_dir_bridges_v1.return_value = _native.OK
        with mock.patch.object(_native, "_take", return_value=(0, "", b"")):
            _native.Runtime.open(library, "/engine", "1", "00" * 32)
            _native.Runtime.open(library, "/engine", "1", "00" * 32, bridges=("br0", "br-1"))
        old = library.nestlet_runtime_open_dir_v1.call_args.args
        new = library.nestlet_runtime_open_dir_bridges_v1.call_args.args
        self.assertEqual(len(old), 9)
        self.assertEqual(len(new), 10)
        self.assertEqual(ctypes.string_at(new[7].data, new[7].len), b"br0,br-1")

    def test_old_library_rejects_bridges(self) -> None:
        library = mock.Mock(spec=["nestlet_runtime_open_dir_v1"])
        with self.assertRaisesRegex(EngineError, "does not support embedded bridges"):
            _native.Runtime.open(library, "/engine", "1", "00" * 32, bridges=("br0",))
        library.nestlet_runtime_open_dir_v1.assert_not_called()


class Loading(unittest.TestCase):
    def setUp(self) -> None:
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.path = os.path.join(directory.name, "library.so")

    def refused(self, sha256: str, message: str, path: str | None = None) -> None:
        with self.assertRaisesRegex(EngineError, message):
            _native.load(path or self.path, sha256)

    def test_anything_but_the_pinned_file_is_refused(self) -> None:
        digest = hashlib.sha256(b"library").hexdigest()
        self.refused(digest, "cannot open")
        self.refused(digest, "cannot open", os.path.dirname(self.path))
        Path(self.path).write_bytes(b"library.")
        self.refused(digest, "modified")
        Path(self.path).write_bytes(b"library")
        # In another process: glibc answers a descriptor's path with what it loaded from it before.
        program = "import sys; from nestlet._native import load; load(*sys.argv[1:])"
        failed = subprocess.run(
            [sys.executable, "-c", program, self.path, digest], capture_output=True, text=True
        )
        self.assertIn("EngineError: cannot load the engine library", failed.stderr)
        os.symlink(self.path, self.path + ".link")
        self.refused(digest, "cannot open", self.path + ".link")

    @unittest.skipUnless(pin.LIBRARY_SHA256 and ENGINE.is_dir(), "no engine installed")
    def test_another_abi_version_is_refused(self) -> None:
        library = str(ENGINE / "lib" / "libnestlet_ffi.so")
        with mock.patch.object(_native, "ABI_VERSION", 99):
            self.refused(pin.LIBRARY_SHA256, "needs 99", library)
        with mock.patch.dict(_native.FUNCTIONS, nestlet_missing_v1=(None, ())):
            self.refused(pin.LIBRARY_SHA256, "has no nestlet_missing_v1", library)
