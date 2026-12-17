import test from 'node:test';
import assert from 'node:assert/strict';
import { status } from '@grpc/grpc-js';
import { Network } from '../../../dist/index.js';
import { Fail, fakeHost, field, kind } from '../../support/machines-host.mjs';
import { lifecycleHandlers } from '../../support/lifecycle-host.mjs';

/** @param {import('../../../dist/index.js').NestletClient} client */
const started = (client) => client.machines.builder('web').system('b').cpus(1).memoryMiB(1).start();

await test('restart boots a stopped machine again with the same id and name', async () => {
  const host = await fakeHost(lifecycleHandlers());
  try {
    const machine = await started(host.client);
    await assert.rejects(machine.restart(), kind('failed-precondition'));
    await machine.stop();
    assert.equal(machine.state, 'stopped');
    await machine.restart({ startTimeoutMs: 45_000 });
    assert.equal(machine.state, 'running');
    assert.equal(machine.id, 'm-1');
    assert.equal(machine.name, 'web');
    assert.deepEqual(
      host.requests.restart.map((r) => [r.machineId, r.startTimeoutMs]),
      [
        ['m-1', 0],
        ['m-1', 45_000],
      ],
    );
    await machine.stop();
    await machine.restart({ startTimeoutMs: 0 });
    assert.equal(machine.state, 'running');
    assert.equal(host.requests.restart.at(-1)?.startTimeoutMs, 0);
    // Each restart is its own request, so a host that replays by request id repeats nothing.
    const ids = host.requests.restart.map((r) => r.requestId);
    assert.ok(ids.every(Boolean));
    assert.equal(new Set(ids).size, ids.length);
  } finally {
    await host.close();
  }
});

await test('a machine that had a volume cannot restart', async () => {
  const host = await fakeHost(lifecycleHandlers());
  try {
    const mounted = await host.client.machines.builder().system('b').mount('data', '/data').start();
    await mounted.stop();
    await assert.rejects(mounted.restart(), kind('restart-unsupported'));
    assert.equal(mounted.state, 'stopped');
    const net = await host.client.machines
      .builder()
      .system('b')
      .network(Network.bridge('br0').dhcp())
      .start();
    await net.stop();
    await net.restart();
    assert.equal(net.state, 'running');
    await assert.rejects(
      host.client.machines
        .builder()
        .system('b')
        .start()
        .then((m) => m.restart()),
      kind('failed-precondition'),
    );
  } finally {
    await host.close();
  }
});

await test('bad options send nothing and an unknown machine is not found', async () => {
  const host = await fakeHost(lifecycleHandlers());
  try {
    const machine = await started(host.client);
    await assert.rejects(machine.restart({ startTimeoutMs: -1 }), field('startTimeoutMs'));
    assert.equal(host.requests.restart.length, 0);
  } finally {
    await host.close();
  }
  const other = await fakeHost({
    ...lifecycleHandlers(),
    restart: () => {
      throw new Fail(status.NOT_FOUND);
    },
  });
  try {
    const machine = await started(other.client);
    await machine.stop();
    await assert.rejects(machine.restart(), kind('not-found'));
  } finally {
    await other.close();
  }
});

await test('a failed boot leaves the machine stopped and restartable', async () => {
  const host = await fakeHost(lifecycleHandlers([status.INTERNAL, status.DEADLINE_EXCEEDED]));
  try {
    const machine = await started(host.client);
    await machine.stop();
    await assert.rejects(machine.restart(), kind('internal'));
    assert.equal(machine.state, 'stopped');
    await assert.rejects(machine.restart(), kind('deadline-exceeded'));
    assert.equal(machine.state, 'stopped');
    await machine.restart();
    assert.equal(machine.state, 'running');
  } finally {
    await host.close();
  }
});

await test('an aborted signal rejects the restart', async () => {
  const host = await fakeHost(lifecycleHandlers());
  try {
    const machine = await started(host.client);
    await machine.stop();
    await assert.rejects(machine.restart({ signal: AbortSignal.abort() }));
    assert.equal(machine.state, 'stopped');
  } finally {
    await host.close();
  }
});
