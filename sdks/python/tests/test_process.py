"""Interactive processes, against a host that a test controls."""

from __future__ import annotations

import asyncio
from collections.abc import AsyncIterator
from typing import Any

import grpc
from google.protobuf.message import Message

from nestlet import (
    ConfigError,
    NestletError,
    OperationError,
    ProcessExit,
    ProtocolError,
    TerminalSize,
)
from nestlet._process import INPUT_BYTES, OUTPUT_BYTES
from nestlet.machines.v1.process_pb2 import RunMachineProcessResponse as Reply

from .fake import HostCase, Requests, fail, forever


def exited(code: int) -> Reply:
    reply = Reply()
    reply.exit.code = code
    return reply


async def cat(requests: Requests, context: Any) -> AsyncIterator[Message]:
    async for request in requests:
        if request.eof:
            break
        yield Reply(stdout=request.stdin)
    yield exited(0)


class Processes(HostCase):
    async def test_a_conversation(self) -> None:
        process = await self.process(then=cat, stdin=True)
        data = bytes(range(256)) * 10_000

        async def feed() -> None:
            await process.stdin.write(data)
            await process.stdin.write("ñ")
            await process.stdin.close()

        _, output, errors = await asyncio.gather(
            feed(), process.stdout.read(), process.stderr.read()
        )
        self.assertEqual((output, errors), (data + "ñ".encode(), b""))
        self.assertEqual(await process.wait(), ProcessExit(0, None))
        (messages,) = [sent for name, sent in self.host.calls if name == "RunMachineProcess"]
        self.assertLessEqual(max(len(message.stdin) for message in messages), INPUT_BYTES)
        with self.assertRaises(OperationError):
            await process.stdin.write(b"late")
        await process.stdin.close()
        process.kill()
        self.assertEqual(await process.wait(), ProcessExit(0, None))

    async def test_unread_output_is_bounded_and_not_lost(self) -> None:
        part, count, sent = b"x" * (1 << 18), 200, 0

        async def flood(requests: Requests, context: Any) -> AsyncIterator[Message]:
            nonlocal sent
            for _ in range(count):
                sent += 1
                yield Reply(stdout=part)
            yield exited(3)

        process = await self.process(then=flood)
        await asyncio.sleep(0.3)
        self.assertLess(process.stdout._size, OUTPUT_BYTES + len(part))
        self.assertLess(sent, count)
        self.assertEqual(len(await process.stdout.read()), count * len(part))
        self.assertEqual(await process.wait(), ProcessExit(3, None))

    async def test_a_block_ends_its_process(self) -> None:
        async with await self.process(Reply(stdout=b"early"), then=forever) as process:
            self.assertEqual(await anext(process.stdout), b"early")
            waiting = asyncio.create_task(process.wait())
            with self.assertRaises(TimeoutError):
                async with asyncio.timeout(0.02):
                    await process.wait()
        self.assertEqual(await waiting, ProcessExit(None, None))
        self.assertEqual(await process.stdout.read(), b"")
        await self.until(lambda: "RunMachineProcess" in self.host.cancelled)
        self.assertNotIn("DeleteMachine", self.host.methods())

    async def test_killing_a_process_whose_output_nobody_reads(self) -> None:
        flood = [Reply(stdout=b"x" * (1 << 20))] * 4
        process = await self.process(*flood, then=forever)
        await asyncio.sleep(0.05)
        process.kill()
        self.assertEqual(await process.wait(), ProcessExit(None, None))
        self.assertGreater(len(await process.stdout.read()), 0)

    async def test_a_lost_host_is_an_error_after_the_output(self) -> None:
        async def lost(requests: Requests, context: Any) -> AsyncIterator[Message]:
            await fail(context, grpc.StatusCode.UNAVAILABLE)
            yield Reply()

        for then in (lost, None):  # with a status, and as if it had ended well
            process = await self.process(Reply(stdout=b"last words"), then=then)
            self.assertEqual(await anext(process.stdout), b"last words")
            for ending in (anext(process.stdout), process.wait(), process.wait()):
                with self.assertRaises(OperationError) as caught:
                    await ending
                self.assertEqual(caught.exception.operation, "spawn")

    async def test_a_closed_client_ends_its_processes_with_an_error(self) -> None:
        process = await self.process(then=forever)
        waiting = asyncio.create_task(process.wait())
        await asyncio.sleep(0)
        await self.client.close()
        for ending in (waiting, process.stdout.read()):
            with self.assertRaisesRegex(NestletError, "closed"):
                await ending

    async def test_terminals(self) -> None:
        async def echo_size(requests: Requests, context: Any) -> AsyncIterator[Message]:
            size = (await anext(requests)).resize
            yield Reply(stdout=f"{size.rows}x{size.cols}".encode())
            yield exited(0)

        process = await self.process(then=echo_size, terminal=TerminalSize(24, 80))
        with self.assertRaises(ConfigError):
            await process.resize(TerminalSize(0, 80))
        await process.resize(TerminalSize(30, 100))
        self.assertEqual(await process.stdout.read(), b"30x100")

        broken = await self.process(Reply(stderr=b"?"), terminal=TerminalSize(24, 80))
        with self.assertRaises(ProtocolError):
            await broken.wait()

    async def test_a_process_without_input_or_terminal(self) -> None:
        process = await self.process(then=forever)
        with self.assertRaises(ConfigError):
            _ = process.stdin
        with self.assertRaises(ConfigError):
            await process.resize(TerminalSize(24, 80))
        process.kill()

    async def test_one_string_is_not_a_command(self) -> None:
        owned = await self.client.machines.start(image="alpine")
        with self.assertRaises(ConfigError):
            await owned.spawn("ls -l")
        self.assertNotIn("RunMachineProcess", self.host.methods())
