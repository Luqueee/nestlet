"""The life of machines and clients, against a host that a test controls."""

from __future__ import annotations

import asyncio
import gc
import time
from collections.abc import AsyncIterator
from typing import Any
from unittest import mock

import grpc
from google.protobuf.message import Message

import nestlet
from nestlet import ConfigError, ErrorKind, MachineState, NestletError, NetworkState, OperationError
from nestlet.machines.v1 import (
    capabilities_pb2,
    exec_pb2,
    machine_pb2,
    network_pb2,
    snapshot_pb2,
    workload_pb2,
)

from .fake import HostCase, Requests, fail, forever, machine, network, reply

DESTROYED = machine(machine_pb2.MACHINE_STATE_DESTROYED)


async def broken(requests: Requests, context: Any) -> AsyncIterator[Message]:
    await fail(context, grpc.StatusCode.INTERNAL, "disk on fire")
    yield machine()


class Ownership(HostCase):
    async def test_a_block_destroys_its_machine_however_it_ends(self) -> None:
        async with self.client.machines.start(image="alpine") as owned:
            self.assertEqual((owned.id, owned.state), ("m1", MachineState.RUNNING))
            await self.until(lambda: "OwnMachine" in self.host.methods())
        self.assertIs(owned.state, MachineState.DESTROYED)
        await self.until(lambda: "OwnMachine" in self.host.cancelled)

        with self.assertRaisesRegex(ValueError, "mine"):
            async with self.client.machines.start(image="alpine"):
                raise ValueError("mine")
        self.assertEqual(self.host.methods().count("DeleteMachine"), 2)

    async def test_a_failed_release_does_not_hide_the_failure_of_the_block(self) -> None:
        self.host.on["DeleteMachine"] = broken
        with self.assertRaises(ExceptionGroup) as caught:
            async with self.client.machines.start(image="alpine"):
                raise ValueError("mine")
        kinds = [type(error) for error in caught.exception.exceptions]
        self.assertEqual(kinds, [ValueError, OperationError])
        self.host.on["DeleteMachine"] = reply(DESTROYED)

    async def test_cancelling_a_block_waits_for_the_release(self) -> None:
        release = asyncio.Event()

        async def slow(requests: Requests, context: Any) -> AsyncIterator[Message]:
            await release.wait()
            yield DESTROYED

        self.host.on["DeleteMachine"] = slow
        inside = asyncio.Event()

        async def program() -> None:
            async with self.client.machines.start(image="alpine"):
                inside.set()
                await asyncio.sleep(60)

        task = asyncio.create_task(program())
        await inside.wait()
        for _ in range(3):  # the later ones reach the release itself
            task.cancel()
            await asyncio.sleep(0.02)
        self.assertFalse(task.done())
        release.set()
        with self.assertRaises(asyncio.CancelledError):
            await task
        self.assertEqual(self.host.methods().count("DeleteMachine"), 1)

    async def test_a_cancelled_start_is_cancelled_in_the_host(self) -> None:
        self.host.on["CreateMachine"] = forever
        task = asyncio.create_task(self._start())
        await self.until(lambda: "CreateMachine" in self.host.methods())
        task.cancel()
        with self.assertRaises(asyncio.CancelledError):
            await task
        await self.until(lambda: self.host.cancelled == ["CreateMachine"])

    async def _start(self) -> nestlet.Machine:
        return await self.client.machines.start(image="alpine")

    async def test_destroy_is_shared_and_may_be_repeated(self) -> None:
        owned = await self._start()
        self.host.on["DeleteMachine"] = broken
        with self.assertRaises(OperationError):
            await owned.destroy()
        self.host.on["DeleteMachine"] = reply(DESTROYED)
        await asyncio.gather(owned.destroy(), owned.destroy())
        await owned.destroy()
        self.assertEqual(self.host.methods().count("DeleteMachine"), 2)

    async def test_closing_a_client_ends_what_it_owns_and_what_it_waits_for(self) -> None:
        await self._start()
        self.host.on["ExecMachineCommand"] = forever
        kept = await self._start()
        kept.abandon()
        running = asyncio.create_task(kept.exec("sleep 60"))
        await self.until(lambda: "ExecMachineCommand" in self.host.methods())
        await asyncio.gather(self.client.close(), self.client.close())
        await self.client.close()
        with self.assertRaisesRegex(NestletError, "closed"):
            await running
        with self.assertRaisesRegex(NestletError, "closed"):
            await self._start()
        self.assertEqual(self.host.methods().count("DeleteMachine"), 1)

    async def test_closing_does_not_wait_forever_for_a_host(self) -> None:
        client = nestlet.connect(socket_path=self.directory / "host.sock")
        await client.machines.start(image="alpine")
        self.host.on["DeleteMachine"] = forever
        with (
            mock.patch("nestlet._session.CLOSE_SECONDS", 0.05),
            self.assertRaisesRegex(NestletError, "in time"),
        ):
            await client.close()
        await self.until(lambda: "DeleteMachine" in self.host.cancelled)

    async def test_a_machine_without_a_client_closes_its_own(self) -> None:
        with mock.patch.dict("os.environ", NESTLET_SOCKET=str(self.directory / "host.sock")):
            async with nestlet.Machine.start(image="alpine") as owned:
                pass
            self.assertIs(owned.state, MachineState.DESTROYED)
            with self.assertRaisesRegex(NestletError, "closed"):
                await owned.exec("true")
            self.host.on["CreateMachine"] = broken
            with self.assertRaises(OperationError):
                await nestlet.Machine.start(image="alpine")

    async def test_leases_and_detached_machines_have_no_owner(self) -> None:
        leased = await self.client.machines.start(image="alpine", lease=True)
        await self.client.machines.start(image="alpine", detached=True)
        self.host.on["RenewMachineLease"] = reply(machine(lease_remaining_ms=60_250))
        self.assertEqual(await leased.renew_lease(), 60.25)
        await self.client.close()
        modes = [request.ownership_mode for request in self.host.sent("CreateMachine")]
        self.assertEqual(
            modes, [workload_pb2.OWNERSHIP_MODE_LEASE, workload_pb2.OWNERSHIP_MODE_DETACHED]
        )
        self.assertNotIn("OwnMachine", self.host.methods())
        self.assertEqual(self.host.methods().count("DeleteMachine"), 1)

    async def test_a_client_belongs_to_its_event_loop(self) -> None:
        await self.client.capabilities()
        with self.assertRaisesRegex(NestletError, "event loop"):
            await asyncio.to_thread(asyncio.run, self.client.capabilities())

    async def test_a_lost_reply_is_asked_for_again(self) -> None:
        async def lost(requests: Requests, context: Any) -> AsyncIterator[Message]:
            await anext(requests)
            self.host.on["CreateMachine"] = reply(machine())
            await fail(context, grpc.StatusCode.UNAVAILABLE)
            yield machine()

        self.host.on["CreateMachine"] = lost
        await self._start()
        first, second = self.host.sent("CreateMachine")
        self.assertEqual(first.request_id, second.request_id)

    async def test_an_unused_start_warns_and_does_nothing(self) -> None:
        pending = self.client.machines.start(image="alpine")
        with self.assertWarns(RuntimeWarning):
            del pending
            gc.collect()
        self.assertEqual(self.host.calls, [])


class Observations(HostCase):
    async def test_the_owner_stream_updates_the_network_and_the_end(self) -> None:
        updates: asyncio.Queue[Message] = asyncio.Queue()

        async def own(requests: Requests, context: Any) -> AsyncIterator[Message]:
            while True:
                yield await updates.get()

        status = network_pb2.NetworkStatus
        forward = network_pb2.TcpEndpoint(address="127.0.0.1", port=4000, guest_tcp_port=80)
        self.host.on["OwnMachine"] = own
        self.host.on["CreateMachine"] = reply(
            machine(network=network(status.STATE_CONFIGURING), forward=forward)
        )
        owned = await self.client.machines.start(image="alpine", network=nestlet.Network.nat())
        self.assertIsNone(owned.ip)
        self.assertEqual(owned.forward and owned.forward.port, 4000)

        updates.put_nowait(machine(network=network(status.STATE_CONFIGURED, 20, "10.0.0.2")))
        await self.until(lambda: owned.ip == "10.0.0.2")
        # An older observation is not news, and one about another machine is not ours.
        updates.put_nowait(machine(network=network(status.STATE_CONFIGURED, 10, "10.0.0.1")))
        updates.put_nowait(machine(DESTROYED.state, machine_id="other"))
        updates.put_nowait(machine(network=network(status.STATE_LOST, 30)))
        await self.until(lambda: owned.ip is None)
        self.assertEqual(owned.network and owned.network.state, NetworkState.LOST)

        self.host.on["StopMachine"] = reply(
            machine(
                machine_pb2.MACHINE_STATE_STOPPED,
                network=network(status.STATE_CONFIGURED, 40, "10.0.0.3"),
                forward=forward,
            )
        )
        await owned.stop()
        self.assertEqual(owned.network and owned.network.state, NetworkState.UNKNOWN)
        self.assertEqual((owned.ip, owned.forward), (None, None))

        updates.put_nowait(DESTROYED)
        await self.until(lambda: owned.state is MachineState.DESTROYED)
        await owned.destroy()
        self.assertNotIn("DeleteMachine", self.host.methods())

    async def test_a_dropped_owner_stream_asks_for_the_state_once(self) -> None:
        self.host.on["OwnMachine"] = broken
        self.host.on["GetMachine"] = reply(machine(machine_pb2.MACHINE_STATE_STOPPED))
        owned = await self.client.machines.start(image="alpine")
        await self.until(lambda: owned.state is MachineState.STOPPED)
        self.assertEqual(self.host.methods().count("OwnMachine"), 1)

    async def test_an_observer_owns_nothing(self) -> None:
        seen = await self.client.machines.open("m1")
        await seen.refresh()
        await self.client.close()
        self.assertEqual(self.host.methods(), ["GetMachine", "GetMachine"])

    async def test_workloads(self) -> None:
        status = workload_pb2.WorkloadStatus(state=workload_pb2.WORKLOAD_STATE_EXITED)
        status.exit.signal = 9
        self.host.on["GetMachine"] = reply(machine(workload=status))
        self.host.on["StartMachineWorkload"] = reply(machine())
        owned = await self.client.machines.start(image="alpine")
        found = await owned.workload()
        assert found is not None and found.exit is not None
        self.assertEqual((found.state, found.exit.signal), (nestlet.WorkloadState.EXITED, 9))
        with self.assertRaises(nestlet.ProtocolError):  # the reply of a start must have one
            await owned.start_workload(["server"], request_id="mine")
        self.assertEqual(self.host.sent("StartMachineWorkload")[0].request_id, "mine")


class Requests_(HostCase):
    async def test_options_reach_the_wire(self) -> None:
        await self.client.machines.start(
            image="alpine",
            cpus=2,
            memory="2GiB",
            mounts=[nestlet.Mount("data", "/data", read_only=True)],
            network_timeout=1.5,
            forward=80,
        )
        (request,) = self.host.sent("CreateMachine")
        self.assertEqual((request.cpus, request.memory_mib), (2, 2048))
        self.assertEqual((request.network_timeout_ms, request.guest_tcp_port), (1500, 80))
        (mount,) = request.mounts
        self.assertEqual((mount.volume, mount.path, mount.read_only), ("data", "/data", True))
        await self.client.machines.start(system="base")
        self.assertFalse(self.host.sent("CreateMachine")[1].HasField("cpus"))

    async def test_a_host_without_system_disks_starts_its_images(self) -> None:
        self.host.on["NegotiateCapabilities"] = reply(
            capabilities_pb2.NegotiateCapabilitiesResponse(images=True, host_id="h1")
        )
        await self.client.machines.start(image="web")
        with self.assertRaises(OperationError):
            await self.client.machines.start(system="base")
        with self.assertRaises(OperationError):
            await self.client.machines.start(snapshot="s")
        self.assertEqual(len(self.host.sent("CreateMachine")), 1)

    async def test_wrong_arguments_send_nothing(self) -> None:
        machines = self.client.machines
        volume: Any = nestlet.Volume(id="v1", name="data", path="/x", mounted=False)
        wrong: Any = [
            ("image", {}),
            ("image", {"image": "alpine", "system": "base"}),
            ("image", {"image": volume}),
            ("detached", {"image": "alpine", "lease": True, "detached": True}),
            ("memory", {"image": "alpine", "memory": "1GiB", "memory_mib": 1024}),
            ("cpus", {"image": "alpine", "cpus": -1}),
            ("mounts", {"image": "alpine", "mounts": ["data"]}),
            ("start_timeout", {"image": "alpine", "start_timeout": 0}),
            ("network", {"image": "alpine", "network": "host"}),
        ]
        for field, options in wrong:
            with self.subTest(field, options=options), self.assertRaises(ConfigError) as caught:
                await machines.start(**options)
            self.assertEqual(caught.exception.field, field)
        with self.assertRaises(TypeError):
            await machines.start(imagen="alpine")  # type: ignore[call-arg]
        self.assertEqual(self.host.calls, [])

    async def test_commands_and_their_limits(self) -> None:
        owned = await self.client.machines.start(image="alpine")
        self.host.on["ExecMachineCommand"] = reply(
            exec_pb2.ExecMachineCommandResponse(stdout=b"hi\n", code=0)
        )
        await owned.exec("echo hi")
        await owned.exec(["echo", "hi"], timeout=2, max_output_bytes=10)
        shell, literal = self.host.sent("ExecMachineCommand")
        self.assertEqual((shell.shell, list(shell.argv)), ("echo hi", []))
        self.assertEqual((literal.shell, list(literal.argv)), ("", ["echo", "hi"]))
        self.assertEqual((literal.timeout_ms, literal.max_output_bytes), (2000, 10))

    async def test_a_timeout_around_a_call_leaves_the_machine(self) -> None:
        owned = await self.client.machines.start(image="alpine")
        self.host.on["ExecMachineCommand"] = forever
        started = time.monotonic()
        with self.assertRaises(TimeoutError):
            async with asyncio.timeout(0.05):
                await owned.exec("sleep 60")
        self.assertLess(time.monotonic() - started, 5)
        await self.until(lambda: "ExecMachineCommand" in self.host.cancelled)
        self.assertNotIn("DeleteMachine", self.host.methods())

    async def test_forks_and_restores_are_owned_too(self) -> None:
        owned = await self.client.machines.start(image="alpine")
        self.host.on["ForkMachine"] = reply(machine(machine_id="m2"))
        restored = snapshot_pb2.RestoreSnapshotResponse(
            machine=machine(machine_id="m3"), clock_refreshed=True, shared_identity=["hostname"]
        )
        self.host.on["RestoreSnapshot"] = reply(restored)

        async def destroyed(requests: Requests, context: Any) -> AsyncIterator[Message]:
            request = await anext(requests)
            yield machine(DESTROYED.state, machine_id=request.machine_id)

        self.host.on["DeleteMachine"] = destroyed
        async with owned.fork(volume_mode="copy") as copy:
            self.assertEqual(copy.id, "m2")
            self.assertEqual(self.host.sent("ForkMachine")[0].source, "m1")
        async with self.client.machines.restore("s1") as back:
            assert back.restored is not None
            self.assertEqual(back.restored.shared_identity, ("hostname",))
        deleted = [request.machine_id for request in self.host.sent("DeleteMachine")]
        self.assertEqual(deleted, ["m2", "m3"])

    async def test_failures_carry_the_reason_and_not_the_text_of_the_host(self) -> None:
        async def missing(requests: Requests, context: Any) -> AsyncIterator[Message]:
            code = grpc.StatusCode.NOT_FOUND
            await fail(context, code, "/var/lib/secret", "not_found", resource="volume")
            yield machine()

        self.host.on["GetVolume"] = missing
        with self.assertRaises(OperationError) as caught:
            await self.client.volumes.open("data")
        error = caught.exception
        self.assertEqual((error.operation, error.reason), ("volumes.open", "not_found"))
        self.assertIs(error.kind, ErrorKind.NOT_FOUND)
        self.assertEqual(dict(error.metadata), {"resource": "volume"})
        self.assertNotIn("secret", str(error) + repr(error) + str(error.detail))

        async def refused(requests: Requests, context: Any) -> AsyncIterator[Message]:
            await fail(context, grpc.StatusCode.FAILED_PRECONDITION, "RUN failed: \x1b[31mno")
            yield machine()

        self.host.on["PublishMachineImage"] = refused
        owned = await self.client.machines.start(image="alpine")
        with self.assertRaises(OperationError) as caught:
            await owned.commit("mine")
        self.assertEqual(caught.exception.detail, "RUN failed: \ufffd[31mno")
