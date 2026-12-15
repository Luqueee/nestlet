import test from 'node:test';
import assert from 'node:assert/strict';
import { status } from '@grpc/grpc-js';
import { MachineError } from '../../../dist/index.js';
import { Fail, fakeHost, field, kind } from '../../support/machines-host.mjs';
import { volumeHandlers } from '../../support/volumes-host.mjs';

const MiB = 1024n * 1024n;

/** @param {Partial<import('../../support/machines-host.mjs').Handlers>} [handlers] */
const volumeHost = (handlers = {}) => fakeHost({ ...volumeHandlers(), ...handlers });

/** @param {import('../../../dist/index.js').NestletClient} client @param {...(import('../../../dist/index.js').Volume | string)[]} mounts */
const start = (client, ...mounts) => {
  let builder = client.machines.builder().system('b').cpus(1).memoryMiB(1);
  for (const [index, volume] of mounts.entries()) builder = builder.mount(volume, `/data${index}`);
  return builder.start();
};

await test('creates, opens and removes volumes as frozen plain data', async () => {
  const host = await volumeHost();
  try {
    const { machines } = host.client;
    const created = await machines.createVolume('data', 64 * 1024 * 1024);
    assert.deepEqual(created, {
      kind: 'volume',
      name: 'data',
      id: 'vol-1',
      sizeBytes: 64n * MiB,
      mounted: false,
    });
    assert.ok(Object.isFrozen(created));
    assert.equal(typeof created.sizeBytes, 'bigint');
    assert.deepEqual(await machines.openVolume('data'), created);
    const big = await machines.createVolume('big', 100n * MiB);
    assert.equal(big.sizeBytes, 100n * MiB);
    assert.deepEqual(await machines.removeVolume(created), created);
    assert.equal((await machines.removeVolume('big')).name, 'big');
    await assert.rejects(machines.openVolume('data'), kind('not-found'));
    assert.deepEqual(
      host.requests.createVolume.map((r) => [r.name, r.sizeBytes]),
      [
        ['data', 64n * MiB],
        ['big', 100n * MiB],
      ],
    );
    assert.deepEqual(
      host.requests.removeVolume.map((r) => r.name),
      ['data', 'big'],
    );
  } finally {
    await host.close();
  }
});

await test('maps volume failures to kinds and never exposes host text', async () => {
  const host = await volumeHost();
  try {
    const { machines } = host.client;
    await machines.createVolume('a', 100n * MiB);
    await assert.rejects(machines.createVolume('a', MiB), kind('already-exists'));
    await assert.rejects(machines.openVolume('nope'), kind('not-found'));
    await assert.rejects(machines.removeVolume('nope'), kind('not-found'));
    // Above the per-volume limit, then above the total quota.
    await assert.rejects(machines.createVolume('huge', 129n * MiB), kind('resource-exhausted'));
    await assert.rejects(machines.createVolume('over', 100n * MiB), kind('resource-exhausted'));
    await machines.createVolume('fits', 92n * MiB);
  } finally {
    await host.close();
  }
  // The host's words are not a contract: a refusal's old wording under a plain reason, or with
  // no reason (an old host), is a plain failure; the reason decides, whatever the operation.
  const leaky = await fakeHost({
    openVolume: () => {
      throw new Fail(status.FAILED_PRECONDITION, 'volume in use: secret', 'failed_precondition');
    },
    createVolume: () => {
      throw new Fail(status.INVALID_ARGUMENT, 'secret host detail', 'invalid_argument');
    },
    removeVolume: () => {
      throw new Fail(status.FAILED_PRECONDITION, 'volume in use: secret');
    },
    snapshot: () => {
      throw new Fail(status.FAILED_PRECONDITION, 'something else', 'unsupported_with_volumes', {
        action: 'snapshotted',
      });
    },
    start: () => {
      throw new Fail(status.FAILED_PRECONDITION, 'unsupported with volumes: secret');
    },
  });
  try {
    const { machines } = leaky.client;
    await assert.rejects(machines.openVolume('v'), kind('failed-precondition'));
    await assert.rejects(machines.removeVolume('v'), kind('failed-precondition'));
    await assert.rejects(machines.createVolume('v', MiB), kind('invalid-argument'));
    await assert.rejects(start(leaky.client), kind('failed-precondition'));
    await assert.rejects(
      machines.snapshot('m', 's'),
      (error) =>
        error instanceof MachineError &&
        error.kind === 'unsupported-with-volumes' &&
        !error.message.includes('secret'),
    );
  } finally {
    await leaky.close();
  }
});

await test('a volume is exclusive to one running machine and mounts are echoed', async () => {
  const host = await volumeHost();
  try {
    const { machines } = host.client;
    const volume = await machines.createVolume('data', 64n * MiB);
    const a = await start(host.client, volume);
    assert.deepEqual(a.mounts, [{ volume: 'data', path: '/data0' }]);
    assert.ok(Object.isFrozen(a.mounts));
    assert.deepEqual(
      host.requests.start[0]?.mounts.map((m) => ({ volume: m.volume, path: m.path })),
      [{ volume: 'data', path: '/data0' }],
    );
    assert.equal((await machines.openVolume('data')).mounted, true);
    await assert.rejects(start(host.client, 'data'), kind('volume-in-use'));
    await assert.rejects(machines.removeVolume(volume), kind('volume-in-use'));
    assert.equal(a.state, 'running');
    await a.stop();
    assert.deepEqual(a.mounts, []);
    assert.equal((await machines.openVolume('data')).mounted, false);
    const b = await start(host.client, 'data');
    assert.deepEqual(b.mounts, [{ volume: 'data', path: '/data0' }]);
    await b.destroy();
    assert.deepEqual(b.mounts, []);
    await machines.removeVolume('data');
  } finally {
    await host.close();
  }
});

await test('snapshot and fork of a machine with mounts are unsupported', async () => {
  const host = await volumeHost();
  try {
    const { machines } = host.client;
    await machines.createVolume('data', 64n * MiB);
    const mounted = await start(host.client, 'data');
    await assert.rejects(mounted.snapshot('s'), kind('unsupported-with-volumes'));
    await assert.rejects(mounted.fork(), kind('unsupported-with-volumes'));
    assert.equal(mounted.state, 'running');
    const plain = await start(host.client);
    assert.equal((await plain.snapshot('s')).name, 's');
    assert.deepEqual(plain.mounts, []);
  } finally {
    await host.close();
  }
});

await test('rejects invalid mount paths before any request', async () => {
  const host = await fakeHost();
  try {
    const builder = host.client.machines.builder().system('b').cpus(1).memoryMiB(1);
    const bad = [
      'data',
      '',
      '/',
      '/data/',
      '//data',
      '/a//b',
      '/a/../b',
      '/..',
      '/a/./b',
      '/a b',
      '/dätä',
      `/${'a'.repeat(255)}`,
      undefined,
    ];
    for (const path of bad)
      assert.throws(() => builder.mount('v', path), field('mount'), String(path));
    assert.doesNotThrow(() => builder.mount('v', `/${'a'.repeat(254)}`));
    assert.doesNotThrow(() => builder.mount('v', '/a-b_c.d/e'));
    const one = builder.mount('v', '/a/b');
    for (const path of ['/a/b', '/a', '/a/b/c'])
      assert.throws(() => one.mount('w', path), field('mount'), path);
    assert.throws(() => builder.mount('.hidden', '/a'), field('mount'));
    assert.throws(() => builder.mount('a/b', '/a'), field('mount'));
    // Siblings that only share a prefix are not nested.
    const both = one.mount('w', '/a/bc').mount('x', '/ab');
    assert.equal(host.requests.start.length, 0);
    const machine = await both.start();
    assert.deepEqual(
      host.requests.start[0]?.mounts.map((m) => m.path),
      ['/a/b', '/a/bc', '/ab'],
    );
    assert.equal(machine.state, 'running');
  } finally {
    await host.close();
  }
});

await test('rejects wrong argument kinds and invalid names and sizes locally', async () => {
  const host = await volumeHost();
  try {
    const { machines } = host.client;
    const disk = await machines.openDisk('base');
    const machine = await start(host.client);
    const snapshot = await machine.snapshot('s');
    const builder = machines.builder().system(disk).cpus(1).memoryMiB(1);
    const wrong = [disk, snapshot, machine, { kind: 'image', name: 'x' }, 5, null, {}];
    for (const value of wrong) {
      assert.throws(() => builder.mount(value, '/a'), field('mount'));
      await assert.rejects(machines.removeVolume(value), field('volume'));
    }
    for (const name of ['', '.x', 'a/b', 'a b', 'x'.repeat(65)])
      await assert.rejects(machines.createVolume(name, MiB), field('name'));
    for (const size of [0, -1, 1.5, Number.NaN, Number.MAX_SAFE_INTEGER + 1, 0n, -1n, 1n << 64n])
      await assert.rejects(machines.createVolume('v', size), field('sizeBytes'));
    for (const size of ['', '0', '-5', '1 MB', '1mb', '5XB'])
      await assert.rejects(machines.createVolume('v', size), field('sizeBytes'));
    await assert.rejects(machines.openVolume(''), field('name'));
    assert.equal(host.requests.createVolume.length, 0);
    assert.equal(host.requests.openVolume.length, 0);
    assert.equal(host.requests.removeVolume.length, 0);
    await assert.rejects(
      machines.createVolume('max', (1n << 64n) - 1n),
      kind('resource-exhausted'),
    );
  } finally {
    await host.close();
  }
});

await test('a volume handle is host-scoped data: another host resolves it by name', async () => {
  const first = await volumeHost();
  const second = await volumeHost();
  try {
    const volume = await first.client.machines.createVolume('data', 64n * MiB);
    await assert.rejects(second.client.machines.removeVolume(volume), kind('not-found'));
    await assert.rejects(start(second.client, volume), kind('not-found'));
    assert.equal(second.requests.removeVolume[0]?.name, 'data');
    await second.client.machines.createVolume('data', 64n * MiB);
    const machine = await start(second.client, volume);
    assert.deepEqual(machine.mounts, [{ volume: 'data', path: '/data0' }]);
  } finally {
    await first.close();
    await second.close();
  }
});

await test('volume calls are rejected without a request when the host has no volumes', async () => {
  const host = await fakeHost({
    negotiate: () => ({ systemDisks: true, volumes: false, maxVolumeBytes: 0n }),
  });
  try {
    const { machines } = host.client;
    await assert.rejects(machines.createVolume('v', MiB), kind('failed-precondition'));
    await assert.rejects(machines.openVolume('v'), kind('failed-precondition'));
    await assert.rejects(machines.removeVolume('v'), kind('failed-precondition'));
    assert.equal(host.requests.createVolume.length, 0);
    assert.equal(host.requests.openVolume.length, 0);
    assert.equal(host.requests.removeVolume.length, 0);
  } finally {
    await host.close();
  }
});

const down = () => {
  throw new Fail(status.UNAVAILABLE);
};

await test('volume calls are never retried after a lost connection', async () => {
  const host = await fakeHost({ createVolume: down, openVolume: down, removeVolume: down });
  try {
    const { machines } = host.client;
    await assert.rejects(machines.createVolume('v', MiB), kind('unavailable'));
    await assert.rejects(machines.openVolume('v'), kind('unavailable'));
    await assert.rejects(machines.removeVolume('v'), kind('unavailable'));
    assert.deepEqual(
      [host.requests.createVolume, host.requests.openVolume, host.requests.removeVolume].map(
        (requests) => requests.length,
      ),
      [1, 1, 1],
    );
  } finally {
    await host.close();
  }
});
