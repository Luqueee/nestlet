from __future__ import annotations

import math
import pickle
import unittest
from typing import Any

from nestlet import ConfigError, ErrorKind, OperationError
from nestlet._values import mebibytes, milliseconds


class Sizes(unittest.TestCase):
    def test_sizes(self) -> None:
        for text, mib in {
            "1": 1,
            "512MiB": 512,
            "2GiB": 2048,
            "2GB": 1908,  # 1907.35
            "1.5GiB": 1536,
            "1536KB": 2,
            "0.5TiB": 1 << 19,
        }.items():
            self.assertEqual(mebibytes(text, None), mib, text)
        self.assertEqual(mebibytes(None, 700), 700)
        self.assertIsNone(mebibytes(None, None))

    def test_wrong_sizes(self) -> None:
        texts = [
            "",
            "0",
            "1.5B",
            "-1",
            "1 GiB",
            "1gib",
            "1GiB\n",
            ".5GiB",
            "1.GiB",
            "9999999999TiB",
        ]
        digit = "\N{ARABIC-INDIC DIGIT ONE}GiB"
        wrong: list[Any] = [*texts, digit, True, 1.5, 1024]
        for value in wrong:
            with self.subTest(value), self.assertRaises(ConfigError) as caught:
                mebibytes(value, None)
            self.assertEqual(caught.exception.field, "memory")


class Durations(unittest.TestCase):
    def test_milliseconds(self) -> None:
        self.assertEqual(milliseconds("timeout", 1.5), 1500)
        self.assertEqual(milliseconds("timeout", 0.0001), 1)
        wrong: list[Any] = [0, -1, math.nan, math.inf, 1e300, 10**400, True, "1"]
        for value in wrong:
            with self.subTest(value), self.assertRaises(ConfigError):
                milliseconds("timeout", value)


class Errors(unittest.TestCase):
    def test_a_refused_pull_names_the_image(self) -> None:
        image = "docker.io/library/app:latest"
        for code, kind, reason in (
            (7, ErrorKind.REGISTRY_DENIED, "does not exist or the host has no access to it"),
            (5, ErrorKind.IMAGE_NOT_FOUND_IN_REGISTRY, "does not exist"),
        ):
            error = OperationError("start", code, kind=kind, metadata={"image": image})
            self.assertEqual(str(error), f"start failed: {kind} (gRPC {code}): {image} {reason}")

    def test_errors_cross_processes(self) -> None:
        error = OperationError(
            "start",
            9,
            kind=ErrorKind.NETWORK_TIMEOUT,
            reason="network_timeout",
            metadata={"a": "b"},
            detail="text",
        )
        copy = pickle.loads(pickle.dumps(error))
        self.assertEqual((str(copy), copy.kind, copy.detail), (str(error), error.kind, "text"))
        self.assertEqual(dict(copy.metadata), {"a": "b"})
        config = pickle.loads(pickle.dumps(ConfigError("cpus", "bad")))
        self.assertEqual((config.field, str(config)), ("cpus", "invalid cpus: bad"))
