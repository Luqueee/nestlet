import test from 'node:test';
import assert from 'node:assert/strict';
import { status } from '@grpc/grpc-js';
import { MachineState } from '../../../dist/generated/machines_pb.js';
import { Fail, fakeHost, wire } from '../../support/machines-host.mjs';

const sleep = (/** @type {number} */ ms) => new Promise((resolve) => setTimeout(resolve, ms));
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

await test('open reports a running machine without starting an owner stream', async () => {
  const host = await fakeHost({ inspect: (r) => wire(r.machineId, MachineState.RUNNING) });
  try {
    const observer = await host.client.machines.open('m-7');
    assert.equal(observer.id, 'm-7');
    assert.equal(observer.state, 'running');
    await sleep(100);
    assert.equal(host.owners.length, 0);
    assert.deepEqual(
      host.requests.inspect.map((r) => r.machineId),
      ['m-7'],
    );
  } finally {
    await host.close();
  }
});

await test('open of an unknown id fails with not_found, and refresh follows the host', async () => {
  let gone = false;
  const host = await fakeHost({
    inspect: (r) => {
      if (gone) throw new Fail(status.NOT_FOUND, 'unknown');
      return wire(r.machineId, MachineState.RUNNING);
    },
  });
  try {
    const observer = await host.client.machines.open('m-1');
    gone = true;
    await assert.rejects(observer.refresh(), { kind: 'not-found' });
    await assert.rejects(host.client.machines.open('m-2'), { kind: 'not-found' });
  } finally {
    await host.close();
  }
});

await test('closing the client with an observer leaves the machine', async () => {
  const host = await fakeHost({ inspect: (r) => wire(r.machineId, MachineState.RUNNING) });
  try {
    await host.client.machines.open('m-1');
    await host.client.close();
    assert.equal(host.requests.destroy.length, 0);
  } finally {
    await host.close();
  }
});

await test('an abandoned machine is not destroyed when the client closes', async () => {
  const host = await fakeHost({ inspect: (r) => wire(r.machineId, MachineState.RUNNING) });
  try {
    const machine = await start(host);
    await until(() => host.owners.length === 1);
    machine.abandon();
    await until(() => host.owners.every((owner) => !owner.open));
    // The host has not reclaimed it, so the handle still works.
    await machine.refresh();
    assert.equal(machine.state, 'running');
    await host.client.close();
    assert.equal(host.requests.destroy.length, 0);
  } finally {
    await host.close();
  }
});

await test('a machine that is not abandoned is destroyed when the client closes', async () => {
  const host = await fakeHost();
  try {
    await start(host);
    await host.client.close();
    assert.equal(host.requests.destroy.length, 1);
  } finally {
    await host.close();
  }
});
