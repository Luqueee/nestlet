"""The conformance runner's own logic; none of it needs the SDK or a host."""

from __future__ import annotations

import asyncio
import tempfile
import unittest
from collections.abc import Mapping
from dataclasses import dataclass
from datetime import UTC, datetime
from pathlib import Path
from typing import Any

from conformance.hosts import ROOT, Host
from conformance.operations import Args, Operation, Output, operations
from conformance.scenarios import load, outcome_of
from conformance.steps import Step, attempt, run_steps
from conformance.values import Failure, Scope, mismatch, pick, resolve

CLIENT: Any = None


@dataclass(frozen=True)
class Capture:
    name: str = "h"
    size_bytes: int = 70
    memory_mib: int = 512
    tags: tuple[str, ...] = ()
    created_at: datetime = datetime(2024, 1, 2, 3, 4, 5, tzinfo=UTC)
    exit_code: int | None = None


def scope(**variables: Any) -> Scope:
    return Scope(Path("/scratch"), Path("/fixtures"), {"disk": "base"}, variables)


class Values(unittest.TestCase):
    def test_paths_read_results_by_their_neutral_names(self) -> None:
        result = {"image": Capture(tags=("a:1",))}
        for path, wanted in {
            "image.sizeBytes": 70,
            "image.memoryMiB": 512,
            "image.createdAt": "2024-01-02T03:04:05.000Z",
            "image.tags.0": "a:1",
            "image.tags.length": 1,
            "image.tags.1": None,
            "image.exitCode": None,
            "nothing.here": None,
        }.items():
            with self.subTest(path):
                self.assertEqual(pick(result, path), wanted)

    def test_value_forms(self) -> None:
        cx = scope(host=Capture())
        unique = resolve({"$unique": "vol"}, cx)
        self.assertRegex(unique, "^vol-[0-9a-f]{8}$")
        self.assertEqual(resolve([{"$unique": "vol"}], cx), [unique])
        self.assertEqual(resolve({"$add": [{"$var": "host.sizeBytes"}, 1]}, cx), 71)
        self.assertIs(resolve({"$var": "host"}, cx), cx.variables["host"])
        self.assertEqual(resolve({"$fixture": "disk"}, cx), "base")
        self.assertEqual(resolve({"$file": "a.tar"}, cx), "/fixtures/a.tar")
        self.assertEqual(resolve({"$scratch": "b.tar"}, cx), "/scratch/b.tar")
        data = resolve({"$bytes": {"length": 300}}, cx)
        self.assertEqual((len(data), data[255], data[256]), (300, 255, 0))
        for missing in ({"$var": "nope"}, {"$fixture": "nope"}):
            with self.assertRaises(Failure):
                resolve(missing, cx)

    def test_a_tree_holds_files_and_links(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            cx = Scope(Path(directory), Path(), {})
            tree = {"d/a.txt": "x", "l": {"link": "../outside"}}
            root = Path(resolve({"$tree": tree}, cx))
            self.assertEqual((root / "d/a.txt").read_text(), "x")
            self.assertEqual(str((root / "l").readlink()), "../outside")

    def test_matchers(self) -> None:
        capture = Capture()
        fields = {"name": "h", "sizeBytes": 70, "memoryMiB": 512, "tags": []}
        fields["createdAt"] = capture.created_at
        for actual, matcher, holds in (
            ("x", {"$ne": "y"}, True),
            ("x", {"$ne": "x"}, False),
            (5, {"$gt": 4}, True),
            (3, {"$gt": 4}, False),
            (None, {"$gt": 4}, False),
            ((1, 2), {"$length": 2}, True),
            (b"ab", {"$length": 3}, False),
            ("abc", {"$matches": "^a"}, True),
            (b"a\r\nb", {"$matches": r"a\r\n"}, True),
            ("a\n", {"$matches": "a$"}, False),
            (None, {"$matches": "a"}, False),
            (b"t", {"$text": "t"}, True),
            (1, {"$exists": True}, True),
            (None, {"$exists": False}, True),
            (None, {"$exists": True}, False),
            (1, True, False),
            (("a",), ["a"], True),
            ({"a": 1}, {"a": 1, "b": 2}, False),
            (capture, fields, True),
            (capture, {"name": "h"}, False),
            (1, {"$unknown": 1}, False),
        ):
            with self.subTest(actual=actual, matcher=matcher):
                self.assertEqual(mismatch(actual, matcher, scope()) is None, holds)


async def _quick(_client: Any, _args: Args, _on: Any) -> str:
    return "done"


async def _block(_client: Any, _args: Args, _on: Any) -> None:
    await asyncio.Event().wait()


async def _pause(_client: Any, _args: Args, _on: Any) -> None:
    await asyncio.sleep(0.1)


class Steps(unittest.IsolatedAsyncioTestCase):
    async def run_all(self, *steps: Step) -> None:
        table: dict[str, Operation] = {"quick": _quick, "block": _block, "pause": _pause}
        host = Host(Path(), {})
        host.client = CLIENT
        await run_steps(host, table, steps, scope())

    async def test_a_call_that_ended_within_its_bound_can_be_awaited_later(self) -> None:
        await self.run_all(
            {"call": "quick", "background": {"name": "a", "withinMs": 40}, "expect": {".": "done"}},
            {"call": "pause"},
            {"await": "a"},
        )

    async def test_a_call_running_at_its_bound_fails(self) -> None:
        with self.assertRaisesRegex(Failure, r"step 2 \(await a\).*did not end within 40 ms$"):
            await self.run_all(
                {"call": "block", "background": {"name": "a", "withinMs": 40}}, {"await": "a"}
            )

    async def test_a_call_left_in_background_is_cancelled_and_named(self) -> None:
        block = {"call": "block", "background": {"name": "a", "withinMs": 5000}}
        with self.assertRaisesRegex(Failure, "background a was never awaited"):
            await self.run_all(block)
        with self.assertRaisesRegex(Failure, "does not map nope .cancelled in background: a"):
            await self.run_all(block, {"call": "nope"})

    async def test_retry_repeats_a_step_until_it_holds_or_the_bound_passes(self) -> None:
        calls = 0

        async def third(_client: Any, _args: Args, _on: Any) -> None:
            nonlocal calls
            calls += 1
            if calls < 3:
                raise ValueError("not yet")

        await attempt(CLIENT, {"x": third}, {"call": "x", "retry": {"withinMs": 5000}}, scope())
        self.assertEqual(calls, 3)
        calls = -1000
        with self.assertRaisesRegex(Failure, "not yet"):
            await attempt(CLIENT, {"x": third}, {"call": "x", "retry": {"withinMs": 300}}, scope())

    async def test_errors_are_judged_by_reason_and_metadata(self) -> None:
        class Refused(Exception):
            reason = "volume_in_use"
            metadata: Mapping[str, str] = {"volume": "data"}

        async def refuse(_client: Any, _args: Args, _on: Any) -> None:
            raise Refused("refused")

        async def judged(**step: Any) -> None:
            await attempt(CLIENT, {"x": refuse}, {"call": "x", **step}, scope())

        await judged(error={"reason": "volume_in_use", "metadata": {"volume": "data"}})
        for step, why in (
            ({}, "failed with volume_in_use: .*'volume': 'data'"),
            ({"error": {"reason": "not_found"}}, "expected not_found"),
            ({"error": {"reason": "volume_in_use", "metadata": {"x": "y"}}}, "x is missing"),
            ({"error": {"reason": "volume_in_use", "metadata": {"volume": "b"}}}, "is not 'b'"),
        ):
            with self.subTest(why), self.assertRaisesRegex(Failure, why):
                await judged(**step)

    async def test_waiting_for_output_ends_with_the_output(self) -> None:
        async def chunks() -> Any:
            yield b"ready\npty-size 24 "
            await asyncio.sleep(0.01)
            yield b"80"

        output = Output()
        reading = asyncio.create_task(output.read_from(chunks()))
        await output.wait_for("pty-size 24 80")
        with self.assertRaisesRegex(Failure, "ended without 'never'.*pty-size"):
            await output.wait_for("never")
        await reading
        with self.assertRaisesRegex(Failure, "did not contain 'never' within 0.01 s"):
            await Output().wait_for("never", 0.01)


class Scenarios(unittest.IsolatedAsyncioTestCase):
    def test_every_operation_of_the_scenarios_is_mapped(self) -> None:
        runner = {"client.close", "client.connect", "host.restart"}
        used = {
            step["call"]
            for scenario in load(ROOT / "api/conformance")
            for step in scenario["steps"]
            if "call" in step
        }
        self.assertEqual(used - runner - operations("", Path()).keys(), set())

    async def test_skips_name_their_cause(self) -> None:
        async def start(_system: Mapping[str, Any]) -> Host:
            raise Failure("startup marker")

        detached = {"call": "start", "args": {"detached": True}}
        exhausted = {"call": "start", "error": {"reason": "resource_exhausted"}}
        for kind, changes, cause, reason in (
            ("engine", {}, None, "startup marker"),
            ("engine", {"host": ["engine"]}, None, "startup marker"),
            ("engine", {"host": ["fake"]}, "execution mode", "not embedded"),
            ("engine", {"steps": [{"call": "host.restart"}]}, "execution mode", "independent"),
            ("engine", {"steps": [{"call": "client.connect"}]}, "execution mode", "independent"),
            ("engine", {"steps": [detached]}, "execution mode", "cannot outlive"),
            ("engine", {"steps": [{**detached, "error": {}}]}, None, "startup marker"),
            ("engine", {"setup": {"system": {"nat": False}}}, "execution mode", ": nat"),
            ("engine", {"setup": {"system": {"max_machines": 1}}}, None, "startup marker"),
            (
                "engine",
                {"setup": {"system": {"max_machines": 1}}, "steps": [exhausted]},
                "execution mode",
                "max_machines limit",
            ),
            ("fake", {"fixtures": ["fault_host"]}, "fixture", "fake host provides no fault_host"),
            ("fake", {}, "host kind", "not fake"),
            ("real", {}, None, "startup marker"),
        ):
            scenario = {"id": "x", "title": "", "verifies": {}, "host": ["real"], "steps": []}
            with self.subTest(kind=kind, changes=changes):
                outcome = await outcome_of({**scenario, **changes}, kind, Path(), start)
                self.assertEqual(outcome["status"], "skipped" if cause else "failed")
                self.assertEqual(outcome.get("cause"), cause)
                self.assertIn(reason, outcome["reason"])


if __name__ == "__main__":
    unittest.main()
