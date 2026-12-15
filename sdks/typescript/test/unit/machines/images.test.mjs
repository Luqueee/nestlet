import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, readFile, readdir, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createHash } from 'node:crypto';
import { MachineError } from '../../../dist/index.js';
import { fakeHost, field, kind, mib } from '../../support/machines-host.mjs';
import { archive, hostId, imageHost, maxArchiveBytes } from '../../support/images-host.mjs';

const roomy = () => ({ systemDisks: true, images: true, hostId, maxArchiveBytes: 100n * mib });
/** Passes a value of the wrong type where the SDK expects a handle. @param {unknown} value */
const loose = (value) => value;

const sha = (/** @type {Buffer} */ bytes) =>
  `sha256:${createHash('sha256').update(bytes).digest('hex')}`;

/** @param {(context: { dir: string, host: Awaited<ReturnType<typeof imageHost>> }) => Promise<void>} body @param {Parameters<typeof imageHost>[0]} [hooks] */
async function withImages(body, hooks) {
  const dir = await mkdtemp(join(tmpdir(), 'nestlet-images-'));
  const host = await imageHost(hooks);
  try {
    await body({ dir, host });
  } finally {
    await host.close();
    await rm(dir, { recursive: true, force: true });
  }
}

/** @param {string} dir @param {number} size @param {string} [name] */
async function archiveFile(dir, size, name = 'image.tar') {
  const bytes = archive(size);
  const path = join(dir, name);
  await writeFile(path, bytes);
  return { bytes, path };
}

const noImageRequests = (/** @type {Awaited<ReturnType<typeof imageHost>>} */ host) =>
  assert.equal(host.catalog.loads.length + host.catalog.refs.length, 0);

await test('negotiate reports the catalog capability, host id and archive limit', async () => {
  await withImages(async ({ host }) => {
    const caps = await host.client.machines.negotiate();
    assert.equal(caps.images, true);
    assert.equal(caps.hostId, hostId);
    assert.equal(caps.maxArchiveBytes, maxArchiveBytes);
  });
});

await test('load streams the file in chunks of at most 1 MiB, header first, and returns a frozen handle', async () => {
  await withImages(async ({ dir, host }) => {
    const { bytes, path } = await archiveFile(dir, 3 * 1024 * 1024 + 5);
    const image = await host.client.machines.loadImage(path, { tag: 'app' });
    assert.deepEqual(image, {
      kind: 'image',
      hostId,
      digest: sha(bytes),
      tags: ['app:latest'],
      sizeBytes: BigInt(bytes.length),
      createdAt: new Date(1_700_000_000_000),
      os: 'linux',
      architecture: 'amd64',
    });
    assert.ok(Object.isFrozen(image) && Object.isFrozen(image.tags));
    const [load] = host.catalog.loads;
    assert.ok(load);
    assert.equal(load.tag, 'app');
    assert.equal(load.parts[0], 'header');
    assert.ok(load.parts.slice(1).every((part) => part === 'data'));
    assert.ok(load.chunks.length >= 4);
    assert.ok(load.chunks.every((chunk) => chunk.length <= 1 << 20));
    assert.ok(Buffer.concat(load.chunks).equals(bytes));
  });
});

await test('load without a tag sends an empty header tag', async () => {
  await withImages(async ({ dir, host }) => {
    const { path } = await archiveFile(dir, 100);
    const image = await host.client.machines.loadImage(path);
    assert.deepEqual(image.tags, []);
    assert.equal(host.catalog.loads[0]?.tag, '');
  });
});

await test('load rejects a missing path, a directory and bad arguments before any request', async () => {
  await withImages(async ({ dir, host }) => {
    const { machines } = host.client;
    await assert.rejects(machines.loadImage(join(dir, 'missing.tar')), field('path'));
    await assert.rejects(machines.loadImage(dir), field('path'));
    await assert.rejects(machines.loadImage(''), field('path'));
    await assert.rejects(machines.loadImage(loose(7)), field('path'));
    const { path } = await archiveFile(dir, 100);
    await assert.rejects(machines.loadImage(path, { tag: '' }), field('tag'));
    assert.equal(host.requests.negotiate.length, 0);
    noImageRequests(host);
  });
});

await test('load rejects an archive above the host limit without sending anything', async () => {
  await withImages(async ({ dir, host }) => {
    const { path } = await archiveFile(dir, Number(maxArchiveBytes) + 1);
    await assert.rejects(host.client.machines.loadImage(path), kind('resource-exhausted'));
    noImageRequests(host);
  });
});

await test('the host refusing an archive as too large maps to resource-exhausted', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nestlet-images-'));
  const host = await imageHost(undefined, { negotiate: roomy });
  try {
    const { path } = await archiveFile(dir, Number(maxArchiveBytes) + 1);
    await assert.rejects(host.client.machines.loadImage(path), (error) => {
      assert.ok(error instanceof MachineError);
      assert.equal(error.kind, 'resource-exhausted');
      assert.doesNotMatch(error.message, /secret/);
      return true;
    });
  } finally {
    await host.close();
    await rm(dir, { recursive: true, force: true });
  }
});

await test('a verification failure is typed and exposes no host text', async () => {
  await withImages(async ({ dir, host }) => {
    const path = join(dir, 'bad.tar');
    await writeFile(path, 'not an image');
    await assert.rejects(host.client.machines.loadImage(path), (error) => {
      assert.ok(error instanceof MachineError);
      assert.equal(error.kind, 'image-verification-failed');
      assert.doesNotMatch(`${error.message} ${error.stack}`, /secret/);
      return true;
    });
  });
});

await test('aborting a load cancels the call', async () => {
  const controller = new AbortController();
  await withImages(
    async ({ dir, host }) => {
      const { path } = await archiveFile(dir, 3 * 1024 * 1024);
      await assert.rejects(
        host.client.machines.loadImage(path, { signal: controller.signal }),
        (error) => error === controller.signal.reason,
      );
      for (let tries = 0; host.catalog.state.cancelled === 0 && tries < 100; tries++)
        await new Promise((resolve) => setTimeout(resolve, 20));
      assert.equal(host.catalog.state.cancelled, 1);
      // An already aborted signal sends nothing.
      await assert.rejects(
        host.client.machines.loadImage(path, { signal: controller.signal }),
        (error) => error === controller.signal.reason,
      );
      assert.equal(host.catalog.loads.length, 1);
    },
    { onLoadChunk: (count) => count === 1 && controller.abort(new Error('stop')) },
  );
});

await test('save writes the exact bytes atomically and refuses an existing path', async () => {
  await withImages(async ({ dir, host }) => {
    const { machines } = host.client;
    const bytes = archive(2 * 1024 * 1024 + 9);
    const image = await machines.loadImage((await archiveFile(dir, bytes.length)).path);
    const out = join(dir, 'out.tar');
    await machines.saveImage(image, out);
    assert.ok((await readFile(out)).equals(bytes));
    assert.deepEqual(
      (await readdir(dir)).filter((name) => name.includes('partial')),
      [],
    );
    assert.deepEqual(host.catalog.refs.at(-1), { hostId, reference: image.digest });
    // Neither a file nor a directory nor a dangling name is overwritten.
    await assert.rejects(machines.saveImage(image, out), field('path'));
    await assert.rejects(machines.saveImage(image, dir), field('path'));
    assert.ok((await readFile(out)).equals(bytes));
    await machines.saveImage(image.digest, join(dir, 'by-digest.tar'));
    assert.ok((await readFile(join(dir, 'by-digest.tar'))).equals(bytes));
  });
});

await test('a failed or aborted save leaves no file behind', async () => {
  await withImages(
    async ({ dir, host }) => {
      const digest = host.catalog.seed(archive(3 * 1024 * 1024), 'big');
      const out = join(dir, 'out.tar');
      await assert.rejects(host.client.machines.saveImage('big', out), kind('unavailable'));
      assert.deepEqual(await readdir(dir), []);
      await assert.rejects(host.client.machines.saveImage('nope', out), kind('not-found'));
      await assert.rejects(host.client.machines.saveImage(digest, join(dir, 'no-dir', 'x')));
      assert.deepEqual(await readdir(dir), []);
    },
    { saveFault: 14 },
  );
  const controller = new AbortController();
  const gate = Promise.withResolvers();
  await withImages(
    async ({ dir, host }) => {
      host.catalog.seed(archive(3 * 1024 * 1024), 'big');
      const saving = host.client.machines.saveImage('big', join(dir, 'out.tar'), {
        signal: controller.signal,
      });
      for (let tries = 0; host.catalog.state.savedChunks === 0 && tries < 100; tries++)
        await new Promise((resolve) => setTimeout(resolve, 20));
      controller.abort(new Error('stop'));
      await assert.rejects(saving, (error) => error instanceof Error && error.message === 'stop');
      gate.resolve(undefined);
      assert.deepEqual(await readdir(dir), []);
    },
    { holdSave: gate.promise.then(() => undefined) },
  );
});

await test('list follows the page tokens until the host sends none and keeps the order', async () => {
  await withImages(
    async ({ dir, host }) => {
      const { machines } = host.client;
      const loaded = [];
      for (const size of [100, 200, 300, 400, 500]) {
        loaded.push(await machines.loadImage((await archiveFile(dir, size, `${size}.tar`)).path));
      }
      const listed = await machines.listImages();
      assert.deepEqual(
        listed.map((image) => image.digest),
        loaded.map((image) => image.digest),
      );
      assert.deepEqual(host.catalog.pageTokens, ['', '2', '4']);
    },
    { pageSize: 2 },
  );
});

await test('list fails instead of following a page token the host sends again', async () => {
  await withImages(
    async ({ dir, host }) => {
      const { machines } = host.client;
      await machines.loadImage((await archiveFile(dir, 100, 'a.tar')).path);
      await machines.loadImage((await archiveFile(dir, 200, 'b.tar')).path);
      await assert.rejects(machines.listImages(), /Invalid Nestlet page token/);
      assert.deepEqual(host.catalog.pageTokens, ['', 'same']);
    },
    { pageSize: 1, stuckToken: true },
  );
});

await test('list, inspect, tag, remove and prune follow the catalog', async () => {
  await withImages(async ({ dir, host }) => {
    const { machines } = host.client;
    assert.deepEqual(await machines.listImages(), []);
    const a = await machines.loadImage((await archiveFile(dir, 100, 'a.tar')).path, { tag: 'a' });
    const b = await machines.loadImage((await archiveFile(dir, 200, 'b.tar')).path);
    const listed = await machines.listImages();
    assert.deepEqual(new Set(listed.map((image) => image.digest)), new Set([a.digest, b.digest]));
    assert.ok(Object.isFrozen(listed));

    const detail = await machines.inspectImage('a');
    assert.deepEqual(detail.image, a);
    assert.deepEqual(detail.layers, [
      {
        digest: `sha256:${'1'.repeat(64)}`,
        sizeBytes: 3n,
        mediaType: 'application/vnd.oci.image.layer.v1.tar',
      },
    ]);
    assert.deepEqual(detail.config, { architecture: 'amd64', config: { Cmd: ['/bin/true'] } });
    assert.deepEqual((await machines.inspectImage(a.digest)).image, a);

    const tagged = await machines.tagImage(b, 'web:1');
    assert.deepEqual(tagged.tags, ['web:1']);
    assert.deepEqual((await machines.tagImage('web:1', 'web:2')).tags, ['web:1', 'web:2']);
    await assert.rejects(machines.tagImage(b, 'bad tag'), kind('invalid-argument'));
    await assert.rejects(machines.tagImage(b, ''), field('tag'));

    // Removing a tag keeps the content; removing a digest deletes it with its tags.
    const byTag = await machines.removeImage('a');
    assert.equal(byTag.contentDeleted, false);
    assert.equal(byTag.image.digest, a.digest);
    assert.ok(host.catalog.has(a.digest));
    const byDigest = await machines.removeImage(b);
    assert.equal(byDigest.contentDeleted, true);
    assert.ok(!host.catalog.has(b.digest));
    await assert.rejects(machines.inspectImage('web:1'), kind('not-found'));

    // `a` is untagged now and nothing uses it.
    const report = await machines.pruneImages();
    assert.deepEqual(report, { removedDigests: [a.digest], reclaimedBytes: 100n });
    assert.ok(Object.isFrozen(report.removedDigests));
    assert.deepEqual(await machines.pruneImages(), { removedDigests: [], reclaimedBytes: 0n });
  });
});

await test('removing content a machine uses is image-in-use, and only for removeImage', async () => {
  await withImages(async ({ dir, host }) => {
    const { machines } = host.client;
    const image = await machines.loadImage((await archiveFile(dir, 100)).path);
    host.catalog.markInUse(image.digest);
    await assert.rejects(machines.removeImage(image), (error) => {
      assert.ok(error instanceof MachineError);
      assert.equal(error.kind, 'image-in-use');
      assert.doesNotMatch(error.message, /sha256/);
      return true;
    });
    assert.ok(host.catalog.has(image.digest));
  });
});

await test('a handle from another host is rejected client-side; a foreign reference is not-found', async () => {
  await withImages(async ({ dir, host }) => {
    const { machines } = host.client;
    const image = await machines.loadImage((await archiveFile(dir, 100)).path);
    const foreign = { ...image, hostId: 'other-host' };
    const before = host.catalog.refs.length;
    for (const use of [
      () => machines.inspectImage(foreign),
      () => machines.tagImage(foreign, 'x'),
      () => machines.removeImage(foreign),
      () => machines.saveImage(foreign, join(dir, 'f.tar')),
    ])
      await assert.rejects(use(), field('image'));
    assert.equal(host.catalog.refs.length, before);
    assert.deepEqual(await readdir(dir), ['image.tar']);
    // A string carries no host id, so only the host can tell the digest is unknown.
    await machines.removeImage(image);
    await assert.rejects(machines.inspectImage(image.digest), kind('not-found'));
  });
});

await test('a handle sends its host id and a string sends none', async () => {
  await withImages(async ({ dir, host }) => {
    const { machines } = host.client;
    const image = await machines.loadImage((await archiveFile(dir, 100)).path, { tag: 'app' });
    host.catalog.refs.length = 0;
    await machines.inspectImage(image);
    await machines.inspectImage('app');
    await machines.inspectImage(image.digest);
    assert.deepEqual(host.catalog.refs, [
      { hostId, reference: image.digest },
      { hostId: '', reference: 'app' },
      { hostId: '', reference: image.digest },
    ]);
  });
});

await test('every image operation refuses before any request when the host has no catalog', async () => {
  const host = await fakeHost();
  const dir = await mkdtemp(join(tmpdir(), 'nestlet-images-'));
  try {
    const { machines } = host.client;
    const { path } = await archiveFile(dir, 100);
    const image = {
      kind: /** @type {const} */ ('image'),
      hostId: 'h',
      digest: sha(Buffer.alloc(1)),
      tags: [],
      sizeBytes: 1n,
      createdAt: undefined,
      os: 'linux',
      architecture: 'amd64',
    };
    for (const use of [
      () => machines.loadImage(path),
      () => machines.saveImage('a', join(dir, 'o.tar')),
      () => machines.listImages(),
      () => machines.inspectImage('a'),
      () => machines.tagImage(image, 'a'),
      () => machines.removeImage('a'),
      () => machines.pruneImages(),
    ])
      await assert.rejects(use(), kind('failed-precondition'));
    assert.deepEqual(await readdir(dir), ['image.tar']);
  } finally {
    await host.close();
    await rm(dir, { recursive: true, force: true });
  }
});

await test('arguments of the wrong kind are rejected before any request', async () => {
  await withImages(async ({ dir, host }) => {
    const { machines } = host.client;
    const wrong = [
      { kind: 'system-disk', id: 'base', digest: 'ab12' },
      { kind: 'volume', name: 'v', sizeBytes: 1n, mounted: false },
      { kind: 'machine', id: 'm-1' },
      { kind: 'snapshot', name: 's' },
      { kind: 'image' },
      '',
      7,
      null,
    ];
    for (const value of wrong) {
      const bad = loose(value);
      await assert.rejects(machines.inspectImage(bad), field('image'));
      await assert.rejects(machines.removeImage(bad), field('image'));
      await assert.rejects(machines.tagImage(bad, 'x'), field('image'));
      await assert.rejects(machines.saveImage(bad, join(dir, 'x.tar')), field('image'));
    }
    assert.equal(host.requests.negotiate.length, 0);
    noImageRequests(host);
    await assert.rejects(machines.saveImage('a', loose(null)), field('path'));
    await assert.rejects(machines.tagImage('a', loose(null)), field('tag'));
  });
});

await test('the builder refuses an image as a boot disk', async () => {
  await withImages(async ({ dir, host }) => {
    const { machines } = host.client;
    const image = await machines.loadImage((await archiveFile(dir, 100)).path);
    assert.throws(() => machines.builder().system(loose(image)), field('system'));
    assert.equal(host.requests.start.length, 0);
  });
});
