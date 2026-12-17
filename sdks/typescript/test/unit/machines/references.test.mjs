import test from 'node:test';
import assert from 'node:assert/strict';
import { status } from '@grpc/grpc-js';
import { InvalidReferenceError, MachineConfigError } from '../../../dist/index.js';
import { Image, Machine, Snapshot, Volume } from '../../../dist/entry.js';
import { MachineState } from '../../../dist/generated/machines_pb.js';
import { Fail, fakeHost, kind, wire } from '../../support/machines-host.mjs';
import { archive, hostId, imageHost, imageMachineHandlers } from '../../support/images-host.mjs';
import { volumeHandlers } from '../../support/volumes-host.mjs';

/** Passes a value of the wrong type where the SDK expects a handle. @param {unknown} value */
const loose = (value) => value;

const invalid = (/** @type {string} */ name) => (/** @type {unknown} */ error) =>
  error instanceof InvalidReferenceError &&
  error instanceof MachineConfigError &&
  error.field === name &&
  /\b(Volume|Snapshot|Image|Machine|SystemDisk|disk|name|machine)\b/.test(error.message);

/** @param {import('../../../dist/index.js').NestletClient} client */
const source = (client) => client.machines.builder('src').system('b').cpus(1).memoryMiB(1).start();

await test('a handle sends name and id; its string sends the name only', async () => {
  const host = await fakeHost(volumeHandlers());
  try {
    const { machines } = host.client;
    const disk = await machines.openDisk('base');
    const volume = await machines.createVolume('data', 1n << 20n);
    const base = machines.builder().cpus(1).memoryMiB(1);
    const first = await base.system(disk).mount(volume, '/a').start();
    await first.stop();
    await base.system('base').mount('data', '/a').start();
    const [byHandle, byString] = host.requests.start;
    assert.equal(byHandle?.diskId, 'base');
    assert.equal(byString?.diskId, 'base');
    assert.deepEqual(
      [byHandle?.mounts, byString?.mounts].map((mounts) =>
        mounts?.map((m) => [m.volume, m.volumeId, m.path]),
      ),
      [[['data', 'vol-1', '/a']], [['data', '', '/a']]],
    );

    await machines.openVolume(volume);
    await machines.openVolume('data');
    assert.deepEqual(
      host.requests.openVolume.map((r) => [r.name, r.id]),
      [
        ['data', 'vol-1'],
        ['data', ''],
      ],
    );
  } finally {
    await host.close();
  }
});

await test('snapshot handles and names select the same snapshot, by id only for the handle', async () => {
  const host = await fakeHost();
  try {
    const { machines } = host.client;
    const running = await source(host.client);
    const snapshot = await running.snapshot('s');
    await machines.restore(snapshot);
    await machines.restore('s');
    await machines.openSnapshot(snapshot);
    await machines.openSnapshot('s');
    await machines.removeSnapshot(snapshot);
    await machines.removeSnapshot('s');
    assert.deepEqual(
      host.requests.restore.map((r) => [r.snapshot, r.snapshotId]),
      [
        ['s', 's-s'],
        ['s', ''],
      ],
    );
    const selected = [
      ['s', 's-s'],
      ['s', ''],
    ];
    assert.deepEqual(
      host.requests.openSnapshot.map((r) => [r.name, r.id]),
      selected,
    );
    assert.deepEqual(
      host.requests.removeSnapshot.map((r) => [r.name, r.id]),
      selected,
    );
  } finally {
    await host.close();
  }
});

await test('a machine handle, its id and its name select the same fork and snapshot source', async () => {
  const host = await fakeHost();
  try {
    const { machines } = host.client;
    const running = await source(host.client);
    await machines.fork(running);
    await machines.fork('m-1');
    await machines.fork('src');
    await machines.snapshot(running, 'a');
    await machines.snapshot('m-1', 'b');
    await running.stop();
    await machines.fork(running);
    await machines.snapshot(running, 'c');
    assert.deepEqual(
      host.requests.fork.map((r) => r.source),
      ['m-1', 'm-1', 'src', 'm-1'],
    );
    assert.deepEqual(
      host.requests.snapshot.map((r) => r.source),
      ['m-1', 'm-1', 'm-1'],
    );
  } finally {
    await host.close();
  }
});

await test('an image handle pins its digest and host; a tag sends neither', async () => {
  const host = await imageHost(undefined, imageMachineHandlers);
  try {
    const digest = host.catalog.seed(archive(100), 'app:1');
    const { machines } = host.client;
    const [image] = await machines.listImages();
    assert.ok(image);
    await machines.builder().image(image).start();
    await machines.builder().image('app:1').start();
    assert.deepEqual(
      host.requests.start.map((r) => [r.image?.hostId, r.image?.reference]),
      [
        [hostId, digest],
        ['', 'app:1'],
      ],
    );
  } finally {
    await host.close();
  }
});

await test('machines made without a name are anonymous and distinct', async () => {
  let count = 0;
  const host = await fakeHost({
    start: () => wire(`m-${++count}`, MachineState.RUNNING),
    fork: () => wire(`m-${++count}`, MachineState.RUNNING),
  });
  try {
    const { machines } = host.client;
    const builder = machines.builder().system('base').cpus(1).memoryMiB(1);
    const a = await builder.start();
    const b = await builder.start();
    const c = await machines.fork(a);
    assert.equal(new Set([a.id, b.id, c.id]).size, 3);
    for (const request of [...host.requests.start, ...host.requests.fork])
      assert.equal(request.name, '');
    for (const machine of [a, b, c]) assert.equal(machine.name, undefined);
  } finally {
    await host.close();
  }
});

await test('wrong kinds throw InvalidReferenceError before any request, even negotiate', async () => {
  const host = await fakeHost(volumeHandlers());
  process.env.NESTLET_SOCKET = host.socket;
  try {
    const { machines } = host.client;
    const disk = await machines.openDisk('base');
    const volume = await machines.createVolume('v', 1n << 20n);
    const running = await source(host.client);
    const snapshot = await running.snapshot('s');
    const sent = () => Object.values(host.requests).reduce((sum, list) => sum + list.length, 0);
    const before = sent();
    const noId = { ...snapshot, id: '' };
    const sync = /** @type {const} */ ([
      ['system', () => machines.builder().system(loose({ id: 'base' }))],
      ['system', () => machines.builder().system(loose(volume))],
      ['image', () => machines.builder().image(loose(5))],
      ['image', () => machines.builder().image(loose(disk))],
      ['mount', () => machines.builder().mount(loose(snapshot), '/a')],
      ['mount', () => machines.builder().mount(loose({ ...volume, id: '' }), '/a')],
      ['mount', () => machines.builder().mount('bad/name', '/a')],
    ]);
    for (const [field, call] of sync) assert.throws(call, invalid(field));
    const notified = /** @type {const} */ ([
      ['source', () => machines.fork(loose(disk))],
      ['source', () => machines.fork(loose(volume))],
      ['source', () => machines.snapshot(loose(snapshot), 'x')],
      ['snapshot', () => machines.restore(loose(volume))],
      ['snapshot', () => machines.restore(loose(noId))],
      ['snapshot', () => machines.removeSnapshot(loose(7))],
      ['name', () => machines.openSnapshot(loose(volume))],
      ['volume', () => machines.removeVolume(loose(snapshot))],
      ['volume', () => machines.removeVolume('.hidden')],
      ['name', () => machines.openVolume(loose(snapshot))],
      ['image', () => machines.saveImage(loose(volume), '/tmp/nestlet-never-written.tar')],
      ['image', () => machines.inspectImage(loose(7))],
      ['image', () => machines.tagImage(loose(snapshot), 't')],
      ['image', () => machines.removeImage(loose({}))],
      ['system', () => Machine.start(loose(7))],
      ['system', () => Machine.start(loose(volume))],
      ['source', () => Machine.fork(loose(disk))],
      ['snapshot', () => Machine.restore(loose(volume))],
      ['name', () => Snapshot.open(loose(volume))],
      ['snapshot', () => Snapshot.remove(loose(volume))],
      ['name', () => Volume.open(loose(snapshot))],
      ['volume', () => Volume.remove(loose(snapshot))],
      ['image', () => Image.save(loose(volume), '/tmp/nestlet-never-written.tar')],
      ['image', () => Image.inspect(loose(7))],
      ['image', () => Image.tag(loose(7), 't')],
      ['image', () => Image.remove(loose(7))],
    ]);
    for (const [field, call] of notified) await assert.rejects(call(), invalid(field));
    assert.equal(sent(), before);
  } finally {
    delete process.env.NESTLET_SOCKET;
    await host.close();
  }
});

await test('the host\u2019s stale, ambiguous and duplicate refusals map to kinds without its text', async () => {
  const secret = 'internal handle is stale: /home/user/secret';
  const host = await fakeHost({
    ...volumeHandlers(),
    openSnapshot: () => {
      throw new Fail(status.NOT_FOUND, secret);
    },
    removeSnapshot: () => {
      throw new Fail(status.NOT_FOUND, secret);
    },
    restore: () => {
      throw new Fail(status.NOT_FOUND, secret);
    },
    fork: () => {
      throw new Fail(status.INVALID_ARGUMENT, secret);
    },
  });
  try {
    const { machines } = host.client;
    const old = await machines.createVolume('data', 1n << 20n);
    await machines.removeVolume(old);
    const current = await machines.createVolume('data', 1n << 20n);
    assert.notEqual(old.id, current.id);
    const stale = [
      () => machines.openVolume(old),
      () => machines.removeVolume(old),
      () => machines.builder().system('base').cpus(1).memoryMiB(1).mount(old, '/a').start(),
      () => machines.openSnapshot('s'),
      () => machines.removeSnapshot('s'),
      () => machines.restore('s'),
    ];
    for (const attempt of stale) await assert.rejects(attempt(), kind('not-found'));
    // The string form selects whatever is named now.
    assert.equal((await machines.openVolume('data')).id, current.id);
    await assert.rejects(machines.fork('x'), (error) => {
      assert.ok(kind('invalid-argument')(error));
      assert.ok(error instanceof Error);
      assert.doesNotMatch(error.message, /secret|stale/);
      return true;
    });
    await assert.rejects(machines.createVolume('data', 1n << 20n), kind('already-exists'));
  } finally {
    await host.close();
  }
  const dup = await fakeHost({
    start: () => {
      throw new Fail(status.ALREADY_EXISTS, secret);
    },
  });
  try {
    await assert.rejects(
      dup.client.machines.builder('web').system('base').cpus(1).memoryMiB(1).start(),
      (error) => {
        assert.ok(kind('already-exists')(error));
        assert.ok(error instanceof Error);
        assert.doesNotMatch(error.message, /secret|stale/);
        return true;
      },
    );
  } finally {
    await dup.close();
  }
});

await test('a retry after a lost connection resends the same ids and request id', async () => {
  let starts = 0;
  let forks = 0;
  let restores = 0;
  const host = await fakeHost({
    ...volumeHandlers(),
    start: (r) => {
      if (++starts === 1) throw new Fail(status.UNAVAILABLE);
      return wire('m-1', MachineState.RUNNING, r.name);
    },
    fork: (r) => {
      if (++forks === 1) throw new Fail(status.UNAVAILABLE);
      return wire('m-fork', MachineState.RUNNING, r.name);
    },
    restore: (r) => {
      if (++restores === 1) throw new Fail(status.UNAVAILABLE);
      return {
        machine: wire('m-restored', MachineState.RUNNING, r.name),
        clockRefreshed: true,
        sharedIdentity: [],
      };
    },
  });
  try {
    const { machines } = host.client;
    const volume = await machines.createVolume('data', 1n << 20n);
    const running = await machines
      .builder()
      .system('base')
      .cpus(1)
      .memoryMiB(1)
      .mount(volume, '/a')
      .start();
    const [s1, s2] = host.requests.start;
    assert.equal(s1?.requestId, s2?.requestId);
    assert.deepEqual(s1?.mounts, s2?.mounts);
    assert.equal(s2?.mounts[0]?.volumeId, volume.id);
    await machines.fork(running);
    const [f1, f2] = host.requests.fork;
    assert.deepEqual(f1, f2);
    const snapshot = await machines.snapshot('m-1', 's');
    await machines.restore(snapshot);
    const [r1, r2] = host.requests.restore;
    assert.equal(host.requests.restore.length, 2);
    assert.deepEqual(r1, r2);
    assert.equal(r2?.snapshotId, snapshot.id);
  } finally {
    await host.close();
  }
});
