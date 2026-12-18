// The image catalog on a real host: verified load, save, tags, pins and pruning.
// No machine is booted.
import assert from 'node:assert/strict';
import { createHash, randomBytes } from 'node:crypto';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { nodeTest } from 'tinfra/node-test';
import t from '#project';

const test = t.test(nodeTest);

/** @param {Uint8Array | string} bytes */
const sha = (bytes) => createHash('sha256').update(bytes).digest('hex');

/** @typedef {{ name: string, body?: string | Uint8Array, type?: string, link?: string }} Entry */

/** A ustar archive of `entries`; `type` is the typeflag (default a regular file). @param {Entry[]} entries */
function tar(entries) {
  /** @type {Buffer[]} */
  const parts = [];
  for (const { name, body = '', type = '0', link = '' } of entries) {
    const data = Buffer.from(body);
    const header = Buffer.alloc(512);
    header.write(name, 0);
    header.write('0000644\0', 100);
    header.write(`${data.length.toString(8).padStart(11, '0')}\0`, 124);
    header.write('00000000000\0', 136);
    header.write('        ', 148);
    header.write(type, 156);
    header.write(link, 157);
    header.write('ustar', 257);
    header.write('00', 263);
    const sum = header.reduce((total, byte) => total + byte, 0);
    header.write(`${sum.toString(8).padStart(6, '0')}\0 `, 148);
    parts.push(header, data, Buffer.alloc((512 - (data.length % 512)) % 512));
  }
  parts.push(Buffer.alloc(1024));
  return Buffer.concat(parts);
}

/**
 * An OCI layout archive with one uncompressed layer. `damage` flips a layer byte afterwards.
 * @param {Entry[]} files @param {{ created?: string, damage?: boolean }} [options]
 */
function layout(files, { created = '2024-01-02T03:04:05Z', damage = false } = {}) {
  const layer = tar(files);
  const arch = process.arch === 'arm64' ? 'arm64' : 'amd64';
  const config = JSON.stringify({
    created,
    architecture: arch,
    os: 'linux',
    config: { Env: ['A=1'] },
    rootfs: { type: 'layers', diff_ids: [`sha256:${sha(layer)}`] },
  });
  const descriptor = (
    /** @type {string} */ mediaType,
    /** @type {Uint8Array | string} */ body,
  ) => ({
    mediaType,
    digest: `sha256:${sha(body)}`,
    size: Buffer.byteLength(body),
  });
  const manifest = JSON.stringify({
    schemaVersion: 2,
    mediaType: 'application/vnd.oci.image.manifest.v1+json',
    config: descriptor('application/vnd.oci.image.config.v1+json', config),
    layers: [descriptor('application/vnd.oci.image.layer.v1.tar', layer)],
  });
  const index = JSON.stringify({
    schemaVersion: 2,
    manifests: [descriptor('application/vnd.oci.image.manifest.v1+json', manifest)],
  });
  const stored = damage ? Buffer.from(layer) : layer;
  if (damage) stored[600] = (stored[600] ?? 0) ^ 1;
  const archive = tar([
    { name: 'blobs/', type: '5' },
    { name: 'blobs/sha256/', type: '5' },
    { name: 'oci-layout', body: '{"imageLayoutVersion":"1.0.0"}' },
    { name: 'index.json', body: index },
    { name: `blobs/sha256/${sha(config)}`, body: config },
    { name: `blobs/sha256/${sha(manifest)}`, body: manifest },
    { name: `blobs/sha256/${sha(layer)}`, body: stored },
  ]);
  return { archive, digest: `sha256:${sha(manifest)}` };
}

const rootfs = [
  { name: 'etc/', type: '5' },
  { name: 'etc/hostname', body: 'nestlet\n' },
  { name: 'etc/localtime', type: '2', link: '/usr/share/zoneinfo/UTC' },
];

test(
  'the catalog verifies, tags, saves, prunes and removes images',
  { needs: ['realClient'] },
  async ({ realClient }) => {
    const client = await realClient(1);
    const dir = mkdtempSync(join(tmpdir(), 'nestlet-images-'));
    /** @param {string} name @param {Uint8Array} bytes */
    const write = (name, bytes) => {
      const path = join(dir, name);
      writeFileSync(path, bytes);
      return path;
    };
    try {
      const { machines } = client;
      const negotiated = await machines.negotiate();
      assert.equal(negotiated.images, true);
      assert.match(negotiated.hostId, /^[0-9a-f]{32}$/);
      const good = layout(rootfs);
      const image = await machines.loadImage(write('a.tar', good.archive), { tag: 'app:1' });
      assert.equal(image.digest, good.digest);
      assert.deepEqual(image.tags, ['app:1']);
      assert.equal(image.hostId, negotiated.hostId);
      assert.equal(image.createdAt?.toISOString(), '2024-01-02T03:04:05.000Z');
      const detail = await machines.inspectImage('app:1');
      assert.equal(detail.layers.length, 1);
      assert.equal(JSON.stringify(detail.config).includes('"A=1"'), true);
      // Saving is reproducible, and the archive loads back to the same digest.
      const first = join(dir, 'saved-1.tar');
      await machines.saveImage(image, first);
      await machines.saveImage(good.digest, join(dir, 'saved-2.tar'));
      assert.deepEqual(readFileSync(first), readFileSync(join(dir, 'saved-2.tar')));
      assert.equal((await machines.loadImage(first)).digest, good.digest);
      assert.equal((await machines.listImages()).length, 1);
      // A corrupted layer and an escaping entry are refused and add nothing.
      const refused = [
        layout(rootfs, { damage: true }),
        layout([{ name: 'a/link', type: '2', link: '../../../etc' }]),
        layout([{ name: '../evil', body: 'x' }]),
      ];
      for (const [n, bad] of refused.entries()) {
        await assert.rejects(
          machines.loadImage(write(`bad-${n}.tar`, bad.archive), { tag: 'bad:1' }),
          { kind: 'image-verification-failed' },
          `refused archive ${n}`,
        );
      }
      assert.equal((await machines.listImages()).length, 1);
      await assert.rejects(machines.inspectImage('bad:1'), { kind: 'not-found' });
      // The host refuses an image handle issued by another host.
      await assert.rejects(machines.inspectImage({ ...image, hostId: 'f'.repeat(32) }), {
        kind: 'not-found',
      });
      // A moved tag leaves the old content; prune frees it once nothing names it.
      const second = layout([...rootfs, { name: 'app', body: 'v2' }]);
      const v2 = await machines.loadImage(write('b.tar', second.archive), { tag: 'app:1' });
      assert.deepEqual((await machines.inspectImage(good.digest)).image.tags, []);
      const pruned = await machines.pruneImages();
      assert.deepEqual(pruned.removedDigests, [good.digest]);
      assert.ok(pruned.reclaimedBytes > 0n);
      await assert.rejects(machines.inspectImage(good.digest), { kind: 'not-found' });
      // Untagging keeps the content; removing by digest deletes it.
      const untagged = await machines.removeImage('app:1');
      assert.equal(untagged.contentDeleted, false);
      assert.equal((await machines.inspectImage(v2.digest)).image.tags.length, 0);
      assert.equal((await machines.removeImage(v2.digest)).contentDeleted, true);
      assert.deepEqual(await machines.listImages(), []);
    } finally {
      await client.close();
      rmSync(dir, { recursive: true, force: true });
    }
  },
);

test(
  'an archive of several megabytes streams in and out intact',
  { needs: ['realClient'] },
  async ({ realClient }) => {
    const client = await realClient(1);
    const dir = mkdtempSync(join(tmpdir(), 'nestlet-images-big-'));
    try {
      const { machines } = client;
      const big = layout([{ name: 'big.bin', body: randomBytes(5 * 1024 * 1024 + 123) }]);
      assert.ok(big.archive.length > 5 * 1024 * 1024);
      const source = join(dir, 'big.tar');
      writeFileSync(source, big.archive);
      const image = await machines.loadImage(source, { tag: 'big:1' });
      assert.equal(image.digest, big.digest);
      const saved = join(dir, 'saved.tar');
      await machines.saveImage('big:1', saved);
      assert.ok(readFileSync(saved).length > 5 * 1024 * 1024, 'the saved archive is short');
      assert.equal((await machines.loadImage(saved)).digest, big.digest);
      await machines.removeImage(big.digest);
      assert.deepEqual(await machines.listImages(), []);
    } finally {
      await client.close();
      rmSync(dir, { recursive: true, force: true });
    }
  },
);
