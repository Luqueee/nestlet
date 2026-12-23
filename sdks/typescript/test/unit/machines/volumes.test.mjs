import test from 'node:test';
import assert from 'node:assert/strict';
import { status } from '@grpc/grpc-js';
import { MachineError } from '../../../dist/index.js';
import { Fail, fakeHost, field, kind } from '../../support/machines-host.mjs';
import { volumeHandlers } from '../../support/volumes-host.mjs';

/** @param {Partial<import('../../support/machines-host.mjs').Handlers>} [handlers] */
const volumeHost = (handlers = {}) => fakeHost({ ...volumeHandlers(), ...handlers });

/** @param {import('../../../dist/index.js').NestletClient} client @param {...(import('../../../dist/index.js').Volume | string)[]} mounts */
const start = (client, ...mounts) => {
  let builder = client.machines.builder().system('b').cpus(1).memoryMiB(1);
  for (const [index, volume] of mounts.entries()) builder = builder.mount(volume, `/data${index}`);
  return builder.start();
};

await test('creates, opens and removes directory volumes as frozen plain data', async () => {
  const host = await volumeHost();
  try {
    const { machines } = host.client;
    const created = await machines.createVolume('data');
    assert.deepEqual(created, {
      kind: 'volume',
      name: 'data',
      id: 'vol-1',
      path: '/srv/nestlet/volumes/data-1',
      mounted: false,
    });
    assert.ok(Object.isFrozen(created));
    assert.deepEqual(await machines.openVolume('data'), created);
    const supplied = await machines.createVolume('shared', { path: '/srv/team/shared' });
    assert.equal(supplied.path, '/srv/team/shared');
    assert.deepEqual(await machines.removeVolume(created), created);
    assert.equal((await machines.removeVolume('shared')).name, 'shared');
    await assert.rejects(machines.openVolume('data'), kind('not-found'));
    assert.deepEqual(
      host.requests.createVolume.map((r) => [r.name, r.path]),
      [
        ['data', undefined],
        ['shared', '/srv/team/shared'],
      ],
    );
    assert.deepEqual(
      host.requests.removeVolume.map((r) => r.name),
      ['data', 'shared'],
    );
  } finally {
    await host.close();
  }
});

await test('maps volume failures to kinds and never exposes host text', async () => {
  const host = await volumeHost();
  try {
    const { machines } = host.client;
    await machines.createVolume('a');
    await assert.rejects(machines.createVolume('a'), kind('already-exists'));
    await assert.rejects(machines.openVolume('nope'), kind('not-found'));
    await assert.rejects(machines.removeVolume('nope'), kind('not-found'));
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
      throw new Fail(
        status.FAILED_PRECONDITION,
        'something else',
        'unsupported_for_image_machines',
        {
          action: 'snapshotted',
        },
      );
    },
    start: () => {
      throw new Fail(status.FAILED_PRECONDITION, 'unsupported with volumes: secret');
    },
  });
  try {
    const { machines } = leaky.client;
    await assert.rejects(machines.openVolume('v'), kind('failed-precondition'));
    await assert.rejects(machines.removeVolume('v'), kind('failed-precondition'));
    await assert.rejects(machines.createVolume('v'), kind('invalid-argument'));
    await assert.rejects(start(leaky.client), kind('failed-precondition'));
    await assert.rejects(
      machines.snapshot('m', 's', { memory: true }),
      (error) =>
        error instanceof MachineError &&
        error.kind === 'unsupported-for-image-machines' &&
        !error.message.includes('secret'),
    );
  } finally {
    await leaky.close();
  }
});

await test('machines mount one volume at once, and mounts are echoed with their options', async () => {
  const host = await volumeHost();
  try {
    const { machines } = host.client;
    const volume = await machines.createVolume('data');
    const builder = machines.builder().system('b').cpus(1).memoryMiB(1);
    const a = await builder.mount(volume, '/data').start();
    assert.deepEqual(a.mounts, [
      { volume: 'data', path: '/data', readOnly: false, guestUid: 0, guestGid: 0 },
    ]);
    assert.ok(Object.isFrozen(a.mounts));
    const b = await builder
      .mount('data', '/ro', { readOnly: true })
      .mount('data', '/owned', { guestUid: 1001, guestGid: 1002 })
      .start();
    assert.deepEqual(b.mounts, [
      { volume: 'data', path: '/ro', readOnly: true, guestUid: 0, guestGid: 0 },
      { volume: 'data', path: '/owned', readOnly: false, guestUid: 1001, guestGid: 1002 },
    ]);
    // Read-write is always sent explicitly, and the guest owner only when given.
    const sent = host.requests.start.map((r) =>
      r.mounts.map((m) => [m.path, m.readOnly, m.guestUid, m.guestGid]),
    );
    assert.deepEqual(sent, [
      [['/data', false, undefined, undefined]],
      [
        ['/ro', true, undefined, undefined],
        ['/owned', false, 1001, 1002],
      ],
    ]);
    assert.equal((await machines.openVolume('data')).mounted, true);
    await assert.rejects(machines.removeVolume(volume), kind('volume-in-use'));
    await a.stop();
    await b.stop();
    assert.deepEqual(a.mounts, []);
    assert.equal((await machines.openVolume('data')).mounted, false);
    await machines.removeVolume('data');
  } finally {
    await host.close();
  }
});

await test('mount options are checked before any request', async () => {
  const host = await volumeHost();
  try {
    const builder = host.client.machines.builder().system('b').cpus(1).memoryMiB(1);
    assert.throws(() => builder.mount('v', '/a', { readOnly: 'yes' }), field('mount'));
    for (const id of [-1, 1.5, 2 ** 32, Number.NaN])
      for (const key of ['guestUid', 'guestGid'])
        assert.throws(() => builder.mount('v', '/a', { [key]: id }), field(key));
    assert.equal(host.requests.start.length, 0);
  } finally {
    await host.close();
  }
});

await test('snapshot and fork of a machine with mounts need an explicit volume mode', async () => {
  const host = await volumeHost();
  try {
    const { machines } = host.client;
    await machines.createVolume('data');
    const mounted = await start(host.client, 'data');
    await assert.rejects(mounted.snapshot('s', { memory: true }), kind('invalid-argument'));
    await assert.rejects(mounted.fork(), kind('invalid-argument'));
    assert.equal(mounted.state, 'running');
    assert.equal(
      (await mounted.snapshot('shared', { memory: true, volumeMode: 'shared' })).name,
      'shared',
    );
    assert.equal(
      (await mounted.snapshot('copy', { memory: true, volumeMode: 'copy' })).name,
      'copy',
    );
    assert.equal((await mounted.fork({ volumeMode: 'copy' })).state, 'running');
    await assert.rejects(mounted.snapshot('x', { volumeMode: 'both' }), field('volumeMode'));
    await assert.rejects(mounted.fork({ volumeMode: 'both' }), field('volumeMode'));
    assert.deepEqual(
      [...host.requests.snapshot, ...host.requests.fork].map((r) => r.volumeMode),
      [0, 1, 2, 0, 2],
    );
    const plain = await start(host.client);
    assert.equal((await plain.snapshot('s', { memory: true })).name, 's');
    assert.deepEqual(plain.mounts, []);
  } finally {
    await host.close();
  }
});

await test('mount paths and overlaps are sent as given for the host to validate', async () => {
  const host = await fakeHost();
  try {
    const builder = host.client.machines.builder().system('b').cpus(1).memoryMiB(1);
    assert.throws(() => builder.mount('v', undefined), field('mount'));
    // The host refuses these; the SDK does not repeat its rules.
    assert.doesNotThrow(() => builder.mount('v', 'data').mount('w', '/a/b').mount('x', '/a'));
    assert.doesNotThrow(() => builder.mount('.hidden', '/a'));
    assert.equal(host.requests.start.length, 0);
    const machine = await builder.mount('v', '/a/b').mount('w', '/a/bc').mount('x', '/ab').start();
    assert.deepEqual(
      host.requests.start[0]?.mounts.map((m) => m.path),
      ['/a/b', '/a/bc', '/ab'],
    );
    assert.equal(machine.state, 'running');
  } finally {
    await host.close();
  }
});
await test('rejects wrong argument kinds and invalid names locally', async () => {
  const host = await volumeHost();
  try {
    const { machines } = host.client;
    const disk = await machines.openDisk('base');
    const machine = await start(host.client);
    const snapshot = await machine.snapshot('s', { memory: true });
    const builder = machines.builder().system(disk).cpus(1).memoryMiB(1);
    const wrong = [disk, snapshot, machine, { kind: 'image', name: 'x' }, 5, null, {}];
    for (const value of wrong) {
      assert.throws(() => builder.mount(value, '/a'), field('mount'));
      await assert.rejects(machines.removeVolume(value), field('volume'));
    }
    await assert.rejects(machines.createVolume(''), field('name'));
    await assert.rejects(machines.createVolume('v', { path: 5 }), field('path'));
    await assert.rejects(machines.openVolume(''), field('name'));
    assert.equal(host.requests.createVolume.length, 0);
    assert.equal(host.requests.openVolume.length, 0);
    assert.equal(host.requests.removeVolume.length, 0);
  } finally {
    await host.close();
  }
});

await test('a volume handle is host-scoped data: another host resolves it by name', async () => {
  const first = await volumeHost();
  const second = await volumeHost();
  try {
    const volume = await first.client.machines.createVolume('data');
    await assert.rejects(second.client.machines.removeVolume(volume), kind('not-found'));
    await assert.rejects(start(second.client, volume), kind('not-found'));
    assert.equal(second.requests.removeVolume[0]?.name, 'data');
    await second.client.machines.createVolume('data');
    const machine = await start(second.client, volume);
    assert.deepEqual(machine.mounts, [
      { volume: 'data', path: '/data0', readOnly: false, guestUid: 0, guestGid: 0 },
    ]);
  } finally {
    await first.close();
    await second.close();
  }
});

await test('volume calls are rejected without a request when the host has no volumes', async () => {
  const host = await fakeHost({
    negotiate: () => ({ systemDisks: true, volumes: false }),
  });
  try {
    const { machines } = host.client;
    await assert.rejects(machines.createVolume('v'), kind('failed-precondition'));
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
    await assert.rejects(machines.createVolume('v'), kind('unavailable'));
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
