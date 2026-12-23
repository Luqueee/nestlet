"""The engine inside this process. Needs an engine installed in `nestlet/_engine`, and KVM and the
image named by NESTLET_TEST_IMAGE for the tests that boot machines."""

from __future__ import annotations

import asyncio
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest
import warnings
from collections.abc import Awaitable, Callable
from pathlib import Path
from unittest import mock

import nestlet
from conformance.hosts import host_binary, host_version, start_fake
from conformance.values import Failure
from nestlet import Client, NestletError, OperationError
from nestlet import _engine_pin as pin
from nestlet._embedded import ENGINE
from nestlet._session import Session

TEST_IMAGE = os.environ.get("NESTLET_TEST_IMAGE", "")


def descendants() -> set[int]:
    """The processes below this one, wherever they were moved in the tree of sessions."""
    parents = {}
    for stat in Path("/proc").glob("[0-9]*/stat"):
        try:
            fields = stat.read_text().rsplit(")", 1)[1].split()
        except OSError:
            continue
        if fields[0] != "Z":
            parents[int(stat.parent.name)] = int(fields[1])
    found: set[int] = set()
    level = {os.getpid()}
    while level := {pid for pid, parent in parents.items() if parent in level}:
        found |= level
    return found


def alive(pid: int) -> bool:
    try:
        return Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[0] != "Z"
    except OSError:
        return False


@unittest.skipUnless(pin.LIBRARY_SHA256 and ENGINE.is_dir(), "no engine installed")
class EngineCase(unittest.IsolatedAsyncioTestCase):
    def setUp(self) -> None:
        self.data = Path(tempfile.mkdtemp(prefix="nestlet-"))
        self.addCleanup(shutil.rmtree, self.data)

    async def asyncSetUp(self) -> None:
        self.client = nestlet.connect(data_dir=self.data)
        self.addAsyncCleanup(self.client.close)

    async def ticking(self, work: Awaitable[object]) -> int:
        """How many times another task ran while `work` did."""
        ticks = 0

        async def tick() -> None:
            nonlocal ticks
            while True:
                await asyncio.sleep(0.001)
                ticks += 1

        ticker = asyncio.create_task(tick())
        await work
        ticker.cancel()
        return ticks


class Runtime(EngineCase):
    async def test_the_loop_runs_while_the_engine_opens(self) -> None:
        self.assertGreater(await self.ticking(self.client.capabilities()), 10)

    async def test_closing_during_a_call_ends_it(self) -> None:
        session: Session = self.client._session
        for _ in range(20):
            stream = await session.duplex("RunMachineProcess")
            waiting = asyncio.create_task(stream.recv())
            await asyncio.sleep(0)
            waiting.cancel()  # a waiter that left does not break the call
            with self.assertRaises(asyncio.CancelledError):
                await waiting
            waiting = asyncio.create_task(stream.recv())
            await asyncio.sleep(0)
            session.release(stream, NestletError("released"))
            with self.assertRaisesRegex(NestletError, "released"):
                await waiting
        stream = await session.duplex("RunMachineProcess")
        waiting = asyncio.create_task(stream.recv())
        await asyncio.sleep(0)
        await asyncio.gather(self.client.close(), self.client.close())
        await self.client.close()
        with self.assertRaisesRegex(NestletError, "closed"):
            await waiting

    async def test_closing_while_it_opens(self) -> None:
        opening = asyncio.create_task(self.client.capabilities())
        await asyncio.sleep(0)
        await self.client.close()
        with self.assertRaisesRegex(NestletError, "closed"):
            await opening

    async def test_a_forked_child_is_refused_and_does_no_harm(self) -> None:
        await self.client.capabilities()
        message = ""
        for uses_it in (True, False):
            reader, writer = os.pipe()
            with warnings.catch_warnings():
                warnings.simplefilter("ignore", DeprecationWarning)
                child = os.fork()
            if child == 0:
                try:
                    if uses_it:
                        asyncio.run(self.client.capabilities())
                except NestletError as error:
                    os.write(writer, str(error).encode())
                finally:
                    os._exit(0)
            os.close(writer)
            with open(reader, "rb") as pipe:
                message += pipe.read().decode()
            os.waitpid(child, 0)
        self.assertRegex(message, "forked; connect a new one")
        self.assertEqual(await self.client.snapshots.list(), [])

    async def test_failures_are_equal_through_both_transports(self) -> None:
        try:
            binary = host_binary()
        except Failure as reason:
            self.skipTest(str(reason))
        host = await start_fake(binary, host_version(binary), {})
        self.addAsyncCleanup(host.stop)
        operations: list[Callable[[Client], Awaitable[object]]] = [
            lambda client: client.volumes.open("missing"),
            lambda client: client.volumes.create("Not A Name"),
            lambda client: client.images.inspect("missing"),
            lambda client: client.snapshots.open("missing"),
            lambda client: client.machines.open("missing"),
            lambda client: client.machines.start(system="missing", name="Not A Name"),
        ]
        for number, operation in enumerate(operations):
            seen = []
            for client in (self.client, host.client):
                with self.assertRaises(OperationError) as caught:
                    await operation(client)
                seen.append(vars(caught.exception))
            with self.subTest(number):
                self.assertEqual(seen[0], seen[1])
                self.assertIsNotNone(seen[0]["reason"])


@unittest.skipUnless(TEST_IMAGE, "NESTLET_TEST_IMAGE is not set")
class Machines(EngineCase):
    async def asyncSetUp(self) -> None:
        await super().asyncSetUp()
        await self.client.images.pull(TEST_IMAGE)

    async def test_a_machine_from_start_to_end(self) -> None:
        start = self.client.machines.start(image=TEST_IMAGE)
        self.assertGreater(await self.ticking(self._keep(start)), 100)
        async with self.machine as owned:
            async with owned.fork() as copy:
                await copy.exec("echo copy > /mark")
            self.assertEqual((await owned.exec("test -e /mark")).exit_code, 1)
            self.assertEqual((await owned.exec("echo still here")).stdout, b"still here\n")
        await self.client.close()
        self.assertEqual(descendants(), set())

    async def _keep(self, start: Awaitable[nestlet.Machine]) -> None:
        self.machine = await start

    async def test_a_cancelled_start_leaves_nothing(self) -> None:
        for delay in (0.0, 0.3, 0.6, 0.9):
            starting = asyncio.create_task(self._keep(self.client.machines.start(image=TEST_IMAGE)))
            await asyncio.sleep(delay)
            starting.cancel()
            with self.assertRaises(asyncio.CancelledError):
                await starting
        await self.client.close()
        self.assertEqual(descendants(), set())

    async def test_processes_and_files(self) -> None:
        async with self.client.machines.start(image=TEST_IMAGE) as owned:
            data = os.urandom(5 << 20)
            await owned.files.write("/data", data)
            async with owned.spawn(["cat"], stdin=True) as cat:
                feeding = asyncio.create_task(self._feed(cat, data))
                self.assertEqual(await cat.stdout.read(), data)
                await feeding
                self.assertEqual((await cat.wait()).exit_code, 0)
            async with owned.spawn(["cat", "/data"]) as unread:
                await asyncio.sleep(0.2)
                self.assertEqual(await unread.stdout.read(), data)
            started = time.monotonic()
            async with owned.spawn(["sleep", "60"]):
                pass
            self.assertLess(time.monotonic() - started, 10)
            async with asyncio.timeout(5):  # the guest is told, not waited for
                while (await owned.exec("pgrep sleep")).exit_code == 0:
                    await asyncio.sleep(0.05)

    @staticmethod
    async def _feed(process: nestlet.Process, data: bytes) -> None:
        await process.stdin.write(data)
        await process.stdin.close()

    async def test_a_killed_program_leaves_no_process(self) -> None:
        """With SIGKILL: during a start, during a process, and with a fork that outlives it."""
        await self.client.close()
        for moment in ("start", "process", "fork"):
            with self.subTest(moment):
                program = subprocess.Popen(
                    [sys.executable, "-W", "ignore", "-m", "tests.killed", moment, str(self.data)],
                    stdout=subprocess.PIPE,
                    env={**os.environ, "NESTLET_TEST_IMAGE": TEST_IMAGE},
                )
                assert program.stdout is not None
                line = await asyncio.to_thread(program.stdout.readline)
                self.assertEqual(line, b"ready\n")
                below = descendants() - {program.pid}
                self.assertTrue(below)
                program.send_signal(signal.SIGKILL)
                program.wait()
                deadline = time.monotonic() + 10
                keeper = int(program.stdout.readline() or 0) if moment == "fork" else 0
                while left := {pid for pid in below if pid != keeper and alive(pid)}:
                    if time.monotonic() > deadline:
                        self.fail(f"still running: {left}")
                    await asyncio.sleep(0.05)
                if keeper:
                    os.kill(keeper, signal.SIGKILL)
                program.stdout.close()

    async def test_a_machine_alone_closes_its_engine(self) -> None:
        await self.client.close()
        with mock.patch.dict(os.environ, NESTLET_DATA_DIR=str(self.data)):
            os.environ.pop("NESTLET_SOCKET", None)
            async with nestlet.Machine.start(image=TEST_IMAGE) as owned:
                self.assertEqual((await owned.exec("true")).exit_code, 0)
            self.assertEqual(descendants(), set())
