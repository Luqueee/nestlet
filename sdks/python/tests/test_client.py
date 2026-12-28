"""What a client connects to, and what it does before anyone uses it."""

from __future__ import annotations

import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from typing import Any
from unittest import mock

import nestlet
from nestlet import ConfigError, EngineError
from nestlet._embedded import EmbeddedTransport
from nestlet._external import ExternalTransport
from nestlet._host import select

IMAGE_FREE = {"NESTLET_SOCKET": "", "NESTLET_DATA_DIR": ""}


def environment(**variables: str) -> Any:
    kept = {name: value for name, value in os.environ.items() if name not in IMAGE_FREE}
    return mock.patch.dict(os.environ, {**kept, **variables}, clear=True)


class Selection(unittest.TestCase):
    def test_the_engine_is_the_default(self) -> None:
        with environment():
            transport = select()._transport
        assert isinstance(transport, EmbeddedTransport)
        self.assertEqual((transport._data_dir, transport._image_cache_limit), ("", 0))

    def test_arguments_and_variables(self) -> None:
        with environment(NESTLET_DATA_DIR="/from/variable"):
            fallback = select(image_cache_limit_mib=512)._transport
            chosen = select(data_dir="/from/argument")._transport
        assert isinstance(fallback, EmbeddedTransport) and isinstance(chosen, EmbeddedTransport)
        self.assertEqual(
            (fallback._data_dir, fallback._image_cache_limit), ("/from/variable", 512 << 20)
        )
        self.assertEqual(chosen._data_dir, "/from/argument")
        with environment(NESTLET_SOCKET="/run/a.sock", NESTLET_DATA_DIR="/data"):
            self.assertIsInstance(select()._transport, ExternalTransport)
            self.assertIsInstance(select(socket_path="/run/b.sock")._transport, ExternalTransport)

    def test_embedded_bridge_allowlist(self) -> None:
        names = ["br0", "br-test.1_2"]
        with environment():
            transport = nestlet.connect(bridges=names)._session._transport
        assert isinstance(transport, EmbeddedTransport)
        names.append("later")
        self.assertEqual(transport._bridges, ("br0", "br-test.1_2"))

        for bridges in ("br0", b"br0", [""], ["a" * 16], ["é"], ["a,b"], ["x", "x"], [1]):
            with (
                self.subTest(bridges=bridges),
                environment(),
                self.assertRaises(ConfigError) as caught,
            ):
                nestlet.connect(bridges=bridges)  # type: ignore[arg-type]
            self.assertEqual(caught.exception.field, "bridges")

        for explicit in (True, False):
            variables = {} if explicit else {"NESTLET_SOCKET": "/run/a.sock"}
            with environment(**variables), self.assertRaises(ConfigError) as caught:
                nestlet.connect(bridges=["br0"], socket_path="/run/a.sock" if explicit else None)
            self.assertEqual(caught.exception.field, "bridges")

    def test_wrong_selections_name_the_argument(self) -> None:
        socket = {"NESTLET_SOCKET": "/run/a.sock"}
        cases: list[tuple[str, dict[str, str], dict[str, Any]]] = [
            ("data_dir", {}, {"socket_path": "/run/a.sock", "data_dir": "/data"}),
            ("data_dir", socket, {"data_dir": "/data"}),
            ("image_cache_limit_mib", socket, {"image_cache_limit_mib": 512}),
            ("image_cache_limit_mib", {}, {"image_cache_limit_mib": 0}),
            ("socket_path", {}, {"socket_path": "relative.sock"}),
            ("socket_path", {}, {"socket_path": ""}),
            ("NESTLET_SOCKET", {"NESTLET_SOCKET": "relative.sock"}, {}),
            ("NESTLET_DATA_DIR", {"NESTLET_DATA_DIR": ""}, {}),
        ]
        for field, variables, arguments in cases:
            with (
                self.subTest(field, variables=variables, arguments=arguments),
                environment(**variables),
                self.assertRaises(ConfigError) as caught,
            ):
                nestlet.connect(**arguments)
            self.assertEqual(caught.exception.field, field)


class Unused(unittest.IsolatedAsyncioTestCase):
    async def test_an_unused_client_touches_nothing(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            data = Path(directory, "data")
            with environment():
                async with nestlet.connect(data_dir=data):
                    pass
                async with nestlet.connect(socket_path=Path(directory, "no.sock")) as client:
                    pass
            self.assertEqual(os.listdir(directory), [])
        with self.assertRaisesRegex(nestlet.NestletError, "closed"):
            await client.capabilities()

    async def test_without_an_engine_the_error_offers_an_external_host(self) -> None:
        for change in (
            mock.patch("nestlet._embedded.ENGINE", Path("/nonexistent")),
            mock.patch("nestlet._engine_pin.LIBRARY_SHA256", ""),
            mock.patch("platform.machine", return_value="aarch64"),
            mock.patch("sys.platform", "darwin"),
        ):
            with environment(), change, self.assertRaises(EngineError) as caught:
                await nestlet.Machine.start(image="alpine")
            self.assertRegex(str(caught.exception), "glibc 2.28|Linux x86-64")
            self.assertIn("NESTLET_SOCKET", str(caught.exception))

    def test_embedded_programs_do_not_load_grpc(self) -> None:
        program = "import sys, nestlet; nestlet.connect(); assert 'grpc' not in sys.modules"
        with environment():
            subprocess.run([sys.executable, "-W", "error", "-c", program], check=True)
