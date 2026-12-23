import test from 'node:test';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import assert from 'node:assert/strict';
import { status } from '@grpc/grpc-js';
import { Image, Machine, Network, Snapshot, SystemDisk, Volume } from '../../dist/entry.js';
import { parseSize } from '../../dist/machine/size.js';
import { MachineState } from '../../dist/generated/machines_pb.js';
import { fakeHost, Fail, field, kind, wire } from '../support/machines-host.mjs';
import { archive, imageHost } from '../support/images-host.mjs';

/**
 * Runs `body` with NESTLET_SOCKET pointing at a fresh fake host, then restores the environment.
 * @param {Parameters<typeof fakeHost>[0]} handlers
 * @param {(host: Awaited<ReturnType<typeof fakeHost>>) => Promise<void>} body
 */
async function withHost(handlers, body) {
  const host = await fakeHost(handlers);
  const saved = process.env.NESTLET_SOCKET;
  process.env.NESTLET_SOCKET = host.socket;
  try {
    await body(host);
  } finally {
    if (saved === undefined) delete process.env.NESTLET_SOCKET;
    else process.env.NESTLET_SOCKET = saved;
    await host.close();
  }
}

/** @param {string | undefined} value @param {() => Promise<void> | void} body */
async function withSocket(value, body) {
  const saved = process.env.NESTLET_SOCKET;
  if (value === undefined) delete process.env.NESTLET_SOCKET;
  else process.env.NESTLET_SOCKET = value;
  try {
    await body();
  } finally {
    if (saved === undefined) delete process.env.NESTLET_SOCKET;
    else process.env.NESTLET_SOCKET = saved;
  }
}

/** @param {import('../../dist/entry.js').Machine} machine */
const stopAfter = (machine) => machine.destroy();

await test('a relative NESTLET_DATA_DIR, or one next to NESTLET_SOCKET, is rejected', async () => {
  const saved = process.env.NESTLET_DATA_DIR;
  try {
    for (const value of ['', 'state']) {
      process.env.NESTLET_DATA_DIR = value;
      assert.throws(() => Machine.builder(), field('NESTLET_DATA_DIR'));
    }
    process.env.NESTLET_DATA_DIR = '/srv/nestlet';
    await withSocket('/nonexistent/host.sock', async () => {
      await assert.rejects(Machine.start('base'), field('NESTLET_DATA_DIR'));
    });
  } finally {
    if (saved === undefined) delete process.env.NESTLET_DATA_DIR;
    else process.env.NESTLET_DATA_DIR = saved;
  }
});

await test('an invalid explicit NESTLET_SOCKET is rejected', async () => {
  for (const value of ['', 'relative/host.sock', './host.sock']) {
    await withSocket(value, async () => {
      assert.throws(() => Machine.builder(), field('NESTLET_SOCKET'));
      await assert.rejects(Machine.start('base'), field('NESTLET_SOCKET'));
      await assert.rejects(Machine.fork('m'), field('NESTLET_SOCKET'));
      await assert.rejects(Machine.restore('s'), field('NESTLET_SOCKET'));
      await assert.rejects(SystemDisk.open('base'), field('NESTLET_SOCKET'));
      await assert.rejects(Snapshot.open('s'), field('NESTLET_SOCKET'));
      await assert.rejects(Snapshot.remove('s'), field('NESTLET_SOCKET'));
      await assert.rejects(Volume.create('v'), field('NESTLET_SOCKET'));
      await assert.rejects(Volume.open('v'), field('NESTLET_SOCKET'));
      await assert.rejects(Volume.remove('v'), field('NESTLET_SOCKET'));
      await assert.rejects(Image.load('/x.tar'), field('NESTLET_SOCKET'));
      await assert.rejects(Image.save('a', '/x.tar'), field('NESTLET_SOCKET'));
      await assert.rejects(Image.list(), field('NESTLET_SOCKET'));
      await assert.rejects(Image.inspect('a'), field('NESTLET_SOCKET'));
      await assert.rejects(Image.tag('a', 'b'), field('NESTLET_SOCKET'));
      await assert.rejects(Image.remove('a'), field('NESTLET_SOCKET'));
      await assert.rejects(Image.prune(), field('NESTLET_SOCKET'));
    });
  }
});

await test('importing and building performs no request; start and builder are equivalent', async () => {
  let count = 0;
  const start = (/** @type {{ name: string }} */ r) =>
    wire(`m-${++count}`, MachineState.RUNNING, r.name);
  await withHost({ start }, async (host) => {
    const builder = Machine.builder().system('base');
    assert.equal(host.requests.negotiate.length + host.requests.start.length, 0);
    const first = await builder.start();
    const second = await Machine.start('base');
    assert.notEqual(first.id, second.id);
    const [a, b] = host.requests.start;
    assert.ok(a && b);
    for (const request of [a, b]) {
      assert.equal(request.diskId, 'base');
      assert.equal(request.network, undefined);
      assert.equal(request.name, '');
      assert.deepEqual(request.mounts, []);
    }
    assert.notEqual(a.requestId, b.requestId);
    await stopAfter(first);
    await stopAfter(second);
  });
});

await test('a disk handle and its id string select the same disk', async () => {
  await withHost({}, async (host) => {
    const disk = await SystemDisk.open('base');
    assert.equal(disk.id, 'base');
    await Machine.start(disk);
    await Machine.start('base');
    assert.deepEqual(
      host.requests.start.map((r) => r.diskId),
      ['base', 'base'],
    );
  });
});

await test('start options reach the request through the builder', async () => {
  await withHost({}, async (host) => {
    const volume = await Volume.create('data');
    const machine = await Machine.start('base', {
      name: 'web',
      cpus: 2,
      memory: '2GB',
      network: Network.bridge('br0').dhcp(),
      mounts: [
        { volume, path: '/data' },
        { volume, path: '/ro', readOnly: true, guestUid: 7 },
      ],
    });
    const [request] = host.requests.start;
    assert.equal(request?.name, 'web');
    assert.equal(request?.cpus, 2);
    assert.equal(request?.memoryMib, 1908);
    assert.equal(request?.network?.bridge, 'br0');
    assert.deepEqual(
      request?.mounts.map((m) => [m.volume, m.path, m.readOnly, m.guestUid, m.guestGid]),
      [
        ['data', '/data', false, undefined, undefined],
        ['data', '/ro', true, 7, undefined],
      ],
    );
    await stopAfter(machine);
    const built = await Machine.builder().system('base').memory(2).start();
    assert.equal(host.requests.start[1]?.memoryMib, 1);
    await stopAfter(built);
  });
});

await test('fork accepts a machine or its id and never reads a string as a disk', async () => {
  await withHost({}, async (host) => {
    const source = await Machine.start('base');
    await Machine.fork(source);
    await Machine.fork(source.id, { memory: '1GiB' });
    await Machine.fork('base');
    const sources = host.requests.fork.map((r) => r.source);
    assert.deepEqual(sources, [source.id, source.id, 'base']);
    assert.equal(host.requests.fork[0]?.name, '');
    assert.equal(host.requests.fork[0]?.memoryMib, 0);
    assert.equal(host.requests.fork[1]?.memoryMib, 1024);
    assert.equal(host.requests.start.length, 1);
    await assert.rejects(Machine.fork(source, { memory: '1GiB', memoryMiB: 1 }), field('memory'));
    assert.equal(host.requests.fork.length, 3);
  });
});

await test('an image and a snapshot both reach the host, which refuses them', async () => {
  const capabilities = { systemDisks: true, images: true, diskSnapshots: true };
  await withHost({ negotiate: () => capabilities }, async (host) => {
    // @ts-expect-error the types allow one source
    await Machine.start({ image: 'alpine', snapshot: 's1' });
    const [request] = host.requests.start;
    assert.deepEqual([request?.image?.reference, request?.snapshot], ['alpine', 's1']);
  });
});

await test('snapshot restore and remove take handles or names', async () => {
  await withHost({}, async (host) => {
    const machine = await Machine.start('base');
    const snapshot = await machine.snapshot('s1');
    assert.equal((await Snapshot.open('s1')).name, 's1');
    await Machine.restore(snapshot);
    await Machine.restore('s1', { name: 'again' });
    assert.deepEqual(
      host.requests.restore.map((r) => r.snapshot),
      ['s1', 's1'],
    );
    await Snapshot.remove(snapshot);
    await Snapshot.remove('s1');
    assert.deepEqual(
      host.requests.removeSnapshot.map((r) => r.name),
      ['s1', 's1'],
    );
  });
});

await test('wrong kinds are rejected before any request', async () => {
  await withHost({}, async (host) => {
    const machine = await Machine.start('base');
    const disk = await SystemDisk.open('base');
    const snapshot = await machine.snapshot('s');
    const volume = await Volume.create('v');
    const sent = () =>
      Object.entries(host.requests)
        .filter(([name]) => name !== 'negotiate')
        .map(([, list]) => list.length);
    const before = sent();
    /** @type {unknown[]} */
    const bad = [snapshot, machine, volume, null, {}, 5];
    for (const value of bad) await assert.rejects(Machine.start(value), field('system'));
    for (const value of [disk, snapshot, volume, null, {}])
      await assert.rejects(Machine.fork(value), field('source'));
    for (const value of [disk, machine, volume, null, {}]) {
      await assert.rejects(Machine.restore(value), field('snapshot'));
      await assert.rejects(Snapshot.remove(value), field('snapshot'));
    }
    for (const value of [disk, machine, snapshot, null, {}])
      await assert.rejects(Volume.remove(value), field('volume'));
    await assert.rejects(
      Machine.start('base', { mounts: [{ volume: disk, path: '/x' }] }),
      field('mount'),
    );
    assert.deepEqual(sent(), before);
  });
});

await test('an invalid plan fails before any start request and names the field', async () => {
  await withHost({}, async (host) => {
    await assert.rejects(Machine.start('base', { cpus: -1 }), field('cpus'));
    await assert.rejects(Machine.start('base', { memory: '2XB' }), field('memory'));
    await assert.rejects(Machine.start('base', { memory: 0 }), field('memory'));
    assert.equal(host.requests.start.length, 0);
  });
});

await test('omitted machine resources stay absent and explicit zero is rejected by the host', async () => {
  await withHost(
    {
      start: (r) => {
        if (r.cpus === 0 || r.memoryMib === 0)
          throw new Fail(status.INVALID_ARGUMENT, 'zero resources', 'invalid_argument');
        return wire('m-1', MachineState.RUNNING, r.name);
      },
    },
    async (host) => {
      const machine = await Machine.start('base');
      await assert.rejects(Machine.start('base', { cpus: 0 }), kind('invalid-argument'));
      await assert.rejects(
        Machine.builder().system('base').memoryMiB(0).start(),
        kind('invalid-argument'),
      );
      assert.equal(host.requests.start[0]?.cpus, undefined);
      assert.equal(host.requests.start[0]?.memoryMib, undefined);
      assert.equal(host.requests.start[1]?.cpus, 0);
      assert.equal(host.requests.start[2]?.memoryMib, 0);
      await stopAfter(machine);
    },
  );
});

await test('a volume path reaches the host as given, and is absent when not given', async () => {
  await withHost({}, async (host) => {
    await Volume.create('a');
    await Volume.create('b', { path: '/srv/b' });
    assert.deepEqual(
      host.requests.createVolume.map((r) => r.path),
      [undefined, '/srv/b'],
    );
    await Machine.start('base', { memory: '2GB' });
    assert.equal(host.requests.start[0]?.memoryMib, 1908);
  });
});

await test('parseSize accepts exact byte sizes and rejects everything else', () => {
  const accepted = /** @type {[number | bigint | string, bigint][]} */ ([
    [1, 1n],
    [1024, 1024n],
    [Number.MAX_SAFE_INTEGER, BigInt(Number.MAX_SAFE_INTEGER)],
    [10n, 10n],
    [1n << 70n, 1n << 70n],
    ['1', 1n],
    ['512B', 512n],
    ['1KB', 1000n],
    ['2MB', 2_000_000n],
    ['3GB', 3_000_000_000n],
    ['1TB', 1_000_000_000_000n],
    ['1KiB', 1024n],
    ['64MiB', 67_108_864n],
    ['2GiB', 2_147_483_648n],
    ['1TiB', 1_099_511_627_776n],
    ['1.5KB', 1500n],
    ['0.5KiB', 512n],
    ['1.0GB', 1_000_000_000n],
    ['2.50GiB', 2_684_354_560n],
  ]);
  for (const [input, bytes] of accepted) assert.equal(parseSize('size', input), bytes, `${input}`);
  const rejected = /** @type {unknown[]} */ ([
    0,
    -1,
    1.5,
    Number.NaN,
    Number.POSITIVE_INFINITY,
    Number.NEGATIVE_INFINITY,
    Number.MAX_SAFE_INTEGER + 1,
    0n,
    -1n,
    '',
    '0',
    '0MB',
    '0.0KB',
    '-1MB',
    '+1MB',
    ' 1MB',
    '1MB ',
    '1 MB',
    '1mb',
    '1Mb',
    '1kb',
    '1KIB',
    '1K',
    '1M',
    '1XB',
    '1MBx',
    'MB',
    '.5MB',
    '5.MB',
    '1e3',
    '0x10',
    '1,5MB',
    '1.5B',
    '0.0001KB',
    'abc',
    null,
    undefined,
    {},
    true,
  ]);
  for (const input of rejected)
    assert.throws(() => parseSize('size', input), field('size'), String(input));
});

await test('memory rounds up to whole MiB and must fit 32 bits', async () => {
  await withHost({}, async (host) => {
    for (const [memory, mib] of /** @type {[number | string, number][]} */ ([
      [1, 1],
      ['1MiB', 1],
      ['1MB', 1],
      ['1049MB', 1001],
      ['2GB', 1908],
      ['4GiB', 4096],
    ])) {
      await Machine.start('base', { memory });
      assert.equal(host.requests.start.at(-1)?.memoryMib, mib, `${memory}`);
    }
    await assert.rejects(Machine.start('base', { memory: `${2 ** 32}MiB` }), field('memory'));
    const count = host.requests.start.length;
    await Machine.start('base', { memory: `${2 ** 32 - 1}MiB` });
    assert.equal(host.requests.start.length, count + 1);
  });
});

await test('clients are keyed by the NESTLET_SOCKET value and are independent', async () => {
  await withHost({}, async (first) => {
    await Machine.start('one');
    await withHost({}, async (second) => {
      await Machine.start('two');
      assert.deepEqual(
        second.requests.start.map((r) => r.diskId),
        ['two'],
      );
    });
    await Machine.start('three');
    assert.deepEqual(
      first.requests.start.map((r) => r.diskId),
      ['one', 'three'],
    );
  });
});

await test('Image drives the catalog of the NESTLET_SOCKET host', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nestlet-entry-images-'));
  const host = await imageHost();
  const saved = process.env.NESTLET_SOCKET;
  process.env.NESTLET_SOCKET = host.socket;
  try {
    const path = join(dir, 'a.tar');
    await writeFile(path, archive(1000));
    const image = await Image.load(path, { tag: 'app' });
    assert.equal(image.kind, 'image');
    assert.deepEqual(await Image.list(), [image]);
    assert.deepEqual((await Image.inspect('app')).image, image);
    const tagged = await Image.tag(image, 'web');
    assert.deepEqual(tagged.tags, ['app:latest', 'web:latest']);
    await Image.save(image, join(dir, 'b.tar'));
    assert.ok((await readFile(join(dir, 'b.tar'))).equals(archive(1000)));
    assert.equal((await Image.remove('web')).contentDeleted, false);
    assert.deepEqual(await Image.prune(), { removedDigests: [], reclaimedBytes: 0n });
    assert.equal((await Image.remove(image)).contentDeleted, true);
    assert.deepEqual(await Image.list(), []);
    assert.equal(host.requests.start.length, 0);
  } finally {
    if (saved === undefined) delete process.env.NESTLET_SOCKET;
    else process.env.NESTLET_SOCKET = saved;
    await host.close();
    await rm(dir, { recursive: true, force: true });
  }
});
