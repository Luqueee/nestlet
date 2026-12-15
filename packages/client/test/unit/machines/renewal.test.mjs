import test from 'node:test';
import assert from 'node:assert/strict';
import { MachineState } from '../../../dist/generated/machines_pb.js';
import { fakeHost, wire } from '../../support/machines-host.mjs';
import { lifecycleHandlers } from '../../support/lifecycle-host.mjs';

const leaseMs = 300;
const negotiate = () => ({
  systemDisks: true,
  machineLeaseMs: leaseMs,
});
const sleep = (/** @type {number} */ ms) => new Promise((resolve) => setTimeout(resolve, ms));
const start = async (/** @type {Awaited<ReturnType<typeof fakeHost>>} */ host) =>
  host.client.machines
    .builder()
    .system(await host.client.machines.openDisk('base'))
    .start();

const open = (
  /** @type {Partial<import('../../support/machines-host.mjs').Handlers>} */ extra = {},
) => fakeHost({ ...lifecycleHandlers(), negotiate, ...extra });

await test('renews running and stopped machines, then stops after destroy', async () => {
  const host = await open();
  try {
    const machine = await start(host);
    await sleep(350);
    const running = host.requests.renew.length;
    assert.ok(running >= 1, 'renewed while running');
    assert.equal(host.requests.renew[0]?.machineId, machine.id);
    await machine.stop();
    await sleep(350);
    const stopped = host.requests.renew.length;
    assert.ok(stopped > running, 'renewed while stopped');
    await machine.restart();
    await sleep(350);
    assert.ok(host.requests.renew.length > stopped, 'renewed after restart');
    await machine.destroy();
    const done = host.requests.renew.length;
    await sleep(350);
    assert.equal(host.requests.renew.length, done);
  } finally {
    await host.close();
  }
});

await test('stops renewing when the client closes', async () => {
  const host = await open();
  try {
    await start(host);
    await sleep(350);
    await host.client.close().catch(() => undefined);
    await sleep(50);
    const done = host.requests.renew.length;
    await sleep(350);
    assert.equal(host.requests.renew.length, done);
  } finally {
    await host.close();
  }
});

await test('a destroyed renewal marks the machine destroyed', async () => {
  const host = await open({ renew: (r) => wire(r.machineId, MachineState.DESTROYED) });
  try {
    const machine = await start(host);
    await sleep(350);
    assert.equal(machine.state, 'destroyed');
    const done = host.requests.renew.length;
    await sleep(350);
    assert.equal(host.requests.renew.length, done);
  } finally {
    await host.close();
  }
});

await test('renews every second when the host states no lease', async () => {
  const host = await open({ negotiate: () => ({ ...negotiate(), machineLeaseMs: 0 }) });
  try {
    await start(host);
    await sleep(500);
    assert.equal(host.requests.renew.length, 0);
    await sleep(700);
    assert.equal(host.requests.renew.length, 1);
  } finally {
    await host.close();
  }
});
