import test from 'node:test';
import assert from 'node:assert/strict';
import { status } from '@grpc/grpc-js';
import { MachineState } from '../../../dist/generated/machines_pb.js';
import { Fail, fakeHost, wire } from '../../support/machines-host.mjs';
import { lifecycleHandlers } from '../../support/lifecycle-host.mjs';

const sleep = (/** @type {number} */ ms) => new Promise((resolve) => setTimeout(resolve, ms));
/** Waits for `condition`, which the client reaches on its own time. */
const until = async (/** @type {() => boolean} */ condition) => {
  for (let waited = 0; !condition(); waited += 10) {
    assert.ok(waited < 3000, 'timed out');
    await sleep(10);
  }
};
const start = async (/** @type {Awaited<ReturnType<typeof fakeHost>>} */ host) =>
  host.client.machines
    .builder()
    .system(await host.client.machines.openDisk('base'))
    .start();

const open = (
  /** @type {Partial<import('../../support/machines-host.mjs').Handlers>} */ extra = {},
) => fakeHost({ ...lifecycleHandlers(), ...extra });

await test('a machine is owned by one stream that stays open through stop and restart', async () => {
  const host = await open();
  try {
    const machine = await start(host);
    await until(() => host.owners.length === 1);
    assert.equal(host.requests.own[0]?.machineId, machine.id);
    await machine.stop();
    await machine.restart();
    // Nothing else is sent to keep the machine alive: the stream is the whole lease.
    const before = host.requests.inspect.length;
    await sleep(300);
    assert.equal(host.requests.inspect.length, before);
    assert.deepEqual(
      host.owners.map((owner) => owner.open),
      [true],
    );
    await machine.destroy();
    await until(() => host.owners.every((owner) => !owner.open));
  } finally {
    await host.close();
  }
});

await test('a forked machine is owned by its own stream', async () => {
  const host = await open();
  try {
    const source = await start(host);
    const child = await source.fork();
    await until(() => host.owners.length === 2);
    assert.deepEqual(
      host.requests.own.map((r) => r.machineId).toSorted(),
      [child.id, source.id].toSorted(),
    );
  } finally {
    await host.close();
  }
});

await test('closing the client cancels every owner stream', async () => {
  const host = await open();
  try {
    await start(host);
    await until(() => host.owners.length === 1);
    await host.client.close().catch(() => undefined);
    await until(() => host.owners.every((owner) => !owner.open));
  } finally {
    await host.close();
  }
});

await test('a machine the host reports destroyed on its owner stream is destroyed and its stream is cancelled', async () => {
  const host = await open();
  try {
    const machine = await start(host);
    await until(() => host.owners.length === 1);
    host.owners[0]?.send(wire(machine.id, MachineState.DESTROYED));
    await until(() => machine.state === 'destroyed');
    await until(() => host.owners.every((owner) => !owner.open));
  } finally {
    await host.close();
  }
});

await test('a stream that ends by itself makes the machine ask the host what became of it', async () => {
  const host = await open({
    inspect: (r) => wire(r.machineId, MachineState.DESTROYED),
  });
  try {
    const machine = await start(host);
    await until(() => host.owners.length === 1);
    // Another owner took the machine over: this stream fails and the machine asks.
    host.owners[0]?.end(new Fail(status.ABORTED, 'a newer owner attached to this machine'));
    await until(() => machine.state === 'destroyed');
    assert.equal(host.requests.inspect.length, 1);
    assert.equal(host.requests.own.length, 1, 'the stream is not reopened');
  } finally {
    await host.close();
  }
});
