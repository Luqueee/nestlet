import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtemp, mkdir, rm, symlink, truncate, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { MachineState } from '../../../dist/generated/machines_pb.js';
import { MachineError } from '../../../dist/index.js';
import { fakeHost, field, kind, mib, wire } from '../../support/machines-host.mjs';
import { fileHost, maxFileBytes } from '../../support/files-host.mjs';

const bound = Number(maxFileBytes);

/** Every byte value, repeated to `size` bytes. */
const pattern = (/** @type {number} */ size) =>
  Uint8Array.from({ length: size }, (_, i) => i % 256);

/** @param {(dir: string) => Promise<void>} body */
async function inDirectory(body) {
  const dir = await mkdtemp(join(tmpdir(), 'nestlet-files-'));
  try {
    await body(dir);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}

await test('round trips binary data in chunks', async () => {
  const host = await fileHost();
  try {
    const data = pattern(3 * Number(mib) + 12_345);
    const written = await host.machine.files.write('/data/blob', data);
    assert.deepEqual(written, { sizeBytes: data.length });
    const [record] = host.writes;
    assert.ok(record);
    assert.equal(record.machineId, 'm-1');
    assert.equal(record.path, '/data/blob');
    assert.equal(record.mode, 0);
    assert.equal(record.chunks, 4);
    assert.equal(record.completed, true);
    const back = await host.machine.files.read('/data/blob', { maxBytes: data.length });
    assert.ok(back instanceof Uint8Array);
    assert.ok(Buffer.from(back).equals(data));
    assert.equal(host.reads[0]?.maxBytes, BigInt(data.length));
    await host.machine.files.write('/mode', new Uint8Array(), { mode: 0o600 });
    assert.equal(host.writes[1]?.mode, 0o600);
    assert.equal(host.writes[1]?.chunks, 0);
    assert.equal((await host.machine.files.read('/mode')).length, 0);
    assert.equal(host.reads[1]?.maxBytes, 0n);
  } finally {
    await host.close();
  }
});

await test('writes a string as UTF-8', async () => {
  const host = await fileHost();
  try {
    const text = 'héllo € 日本';
    assert.deepEqual(await host.machine.files.write('/t', text), {
      sizeBytes: Buffer.byteLength(text),
    });
    assert.equal(host.files.get('/t')?.bytes.toString('utf8'), text);
  } finally {
    await host.close();
  }
});

await test('uploads a local file from disk in chunks', async () => {
  const host = await fileHost();
  try {
    await inDirectory(async (dir) => {
      const data = pattern(3 * Number(mib) + 7);
      const local = join(dir, 'source');
      await writeFile(local, data);
      const result = await host.machine.files.upload(local, '/up', { mode: 0o755 });
      assert.deepEqual(result, { sizeBytes: data.length });
      assert.ok(host.files.get('/up')?.bytes.equals(data));
      assert.equal(host.writes[0]?.mode, 0o755);
      assert.equal(host.writes[0]?.chunks, 4);
      const empty = join(dir, 'empty');
      await writeFile(empty, '');
      assert.deepEqual(await host.machine.files.upload(empty, '/empty'), { sizeBytes: 0 });
    });
  } finally {
    await host.close();
  }
});

await test('refuses a local source that is not a regular file before any request', async () => {
  const host = await fileHost();
  try {
    await inDirectory(async (dir) => {
      const real = join(dir, 'real');
      await writeFile(real, 'x');
      await symlink(real, join(dir, 'link'));
      await mkdir(join(dir, 'dir'));
      execFileSync('mkfifo', [join(dir, 'fifo')]);
      const before = host.requests.negotiate.length;
      for (const name of ['link', 'dir', 'fifo', 'missing'])
        await assert.rejects(
          host.machine.files.upload(join(dir, name), '/up'),
          field('localPath'),
          name,
        );
      await assert.rejects(host.machine.files.upload('', '/up'), field('localPath'));
      assert.equal(host.writes.length, 0);
      assert.equal(host.requests.negotiate.length, before);
    });
  } finally {
    await host.close();
  }
});

await test('refuses data over the negotiated bound before sending anything', async () => {
  const host = await fileHost();
  try {
    await assert.rejects(
      host.machine.files.write('/big', new Uint8Array(bound + 1)),
      kind('file-too-large'),
    );
    await inDirectory(async (dir) => {
      const local = join(dir, 'big');
      await writeFile(local, '');
      await truncate(local, bound + 1);
      await assert.rejects(host.machine.files.upload(local, '/big'), kind('file-too-large'));
      await truncate(local, bound);
      assert.deepEqual(await host.machine.files.upload(local, '/exact'), { sizeBytes: bound });
    });
    assert.equal(host.writes.length, 1);
    assert.equal(host.writes[0]?.path, '/exact');
  } finally {
    await host.close();
  }
});

await test('aborts an upload whose file shrinks while it is sent', async () => {
  const size = 48 * Number(mib);
  /** @type {{ shrink?: () => Promise<void> }} */
  const control = {};
  const host = await fileHost({
    limit: BigInt(size),
    onChunk: (count) => count === 1 && void control.shrink?.(),
  });
  try {
    await inDirectory(async (dir) => {
      const local = join(dir, 'shrinking');
      await writeFile(local, '');
      await truncate(local, size);
      control.shrink = () => truncate(local, 1);
      await assert.rejects(host.machine.files.upload(local, '/s'), field('localPath'));
      assert.equal(host.writes[0]?.completed, false);
      assert.equal(host.files.has('/s'), false);
    });
  } finally {
    await host.close();
  }
});

await test(
  'aborts an upload whose file grows past its size',
  { skip: process.platform !== 'linux' },
  async () => {
    const host = await fileHost();
    try {
      // /proc reports size 0 for a file that has content.
      await assert.rejects(host.machine.files.upload('/proc/version', '/p'), field('localPath'));
      assert.equal(host.files.has('/p'), false);
    } finally {
      await host.close();
    }
  },
);

await test('bounds a read', async () => {
  const host = await fileHost();
  try {
    const { files } = host.machine;
    await files.write('/blob', pattern(3 * Number(mib)));
    // The host default bound applies without maxBytes.
    await assert.rejects(files.read('/blob'), kind('file-too-large'));
    await assert.rejects(files.read('/blob', { maxBytes: 100 }), kind('file-too-large'));
    assert.equal((await files.read('/blob', { maxBytes: bound })).length, 3 * Number(mib));
    await assert.rejects(files.read('/blob', { maxBytes: 0 }), kind('file-too-large'));
    await assert.rejects(files.read('/blob', { maxBytes: bound + 1 }), kind('invalid-argument'));
    for (const maxBytes of [-1, 1.5, Number.NaN])
      await assert.rejects(files.read('/blob', { maxBytes }), field('maxBytes'), String(maxBytes));
    assert.equal(host.reads.length, 5);
    assert.equal(host.reads[3]?.maxBytes, 0n);
    assert.equal(host.reads[4]?.maxBytes, BigInt(bound + 1));
  } finally {
    await host.close();
  }
});

await test('maps host failures to typed errors without leaking host text', async () => {
  const host = await fileHost();
  try {
    const { files } = host.machine;
    const cases = /** @type {const} */ ([
      ['/missing', 'file-not-found'],
      ['/outside', 'path-escape'],
      ['/gone', 'not-found'],
      ['/stopped', 'failed-precondition'],
    ]);
    for (const [path, expected] of cases) {
      for (const operation of [() => files.read(path), () => files.write(path, 'x')])
        await assert.rejects(operation(), (error) => {
          assert.ok(error instanceof MachineError);
          assert.equal(error.kind, expected);
          assert.doesNotMatch(error.message, /secret/);
          return true;
        });
    }
    await assert.rejects(files.write('/nodir/x', 'x'), kind('file-not-found'));
    assert.equal(host.files.size, 0);
  } finally {
    await host.close();
  }
});

await test('validates paths, modes and data before any request', async () => {
  const host = await fileHost();
  try {
    const { files } = host.machine;
    for (const path of ['', 'relative', './a', 'a\0b', '/a\0b', 1, undefined]) {
      // @ts-expect-error deliberately invalid
      await assert.rejects(files.read(path), field('path'));
      // @ts-expect-error deliberately invalid
      await assert.rejects(files.write(path, 'x'), field('path'));
    }
    await assert.rejects(files.upload('/tmp/x', 'rel'), field('remotePath'));
    for (const mode of [-1, 0o10000, 1.5, Number.NaN, Infinity]) {
      await assert.rejects(files.write('/a', 'x', { mode }), field('mode'), String(mode));
      await assert.rejects(files.upload('/tmp/x', '/a', { mode }), field('mode'));
    }
    // @ts-expect-error deliberately invalid
    await assert.rejects(files.write('/a', 5), field('data'));
    // @ts-expect-error deliberately invalid
    await assert.rejects(files.write('/a', null), field('data'));
    assert.equal(host.writes.length + host.reads.length, 0);
  } finally {
    await host.close();
  }
});

await test('rejects when the client closes during a transfer or before one', async () => {
  const hold = Promise.withResolvers();
  const release = () => hold.resolve(undefined);
  const host = await fileHost({ holdRead: hold.promise.then(() => undefined) });
  try {
    const { files } = host.machine;
    await files.write('/blob', pattern(2 * Number(mib)));
    const pending = files.read('/blob');
    pending.catch(() => undefined);
    await new Promise((resolve) => setTimeout(resolve, 50));
    const closing = host.client.close();
    await assert.rejects(pending, /Client is closed/);
    release();
    await closing;
    await assert.rejects(files.write('/after', 'x'), /Client is closed/);
    assert.equal(host.files.has('/after'), false);
  } finally {
    release();
    await host.close();
  }
});

await test('rejects with failed-precondition when the host has no file support', async () => {
  const host = await fakeHost();
  try {
    const machine = await host.client.machines.builder().system('base').start();
    await inDirectory(async (dir) => {
      const local = join(dir, 'f');
      await writeFile(local, 'x');
      await assert.rejects(machine.files.read('/a'), kind('failed-precondition'));
      await assert.rejects(machine.files.write('/a', 'x'), kind('failed-precondition'));
      await assert.rejects(machine.files.upload(local, '/a'), kind('failed-precondition'));
    });
  } finally {
    await host.close();
  }
});

await test('files are on every machine the client returns', async () => {
  const host = await fileHost(undefined, {
    negotiate: () => ({ systemDisks: true, files: true, maxFileBytes, liveDiskCapture: true }),
    fork: () => wire('m-fork', MachineState.RUNNING),
  });
  try {
    const child = await host.client.machines.fork(host.machine);
    assert.equal(child.id, 'm-fork');
    await child.files.write('/f', 'x');
    assert.equal(host.writes[0]?.machineId, 'm-fork');
  } finally {
    await host.close();
  }
});
