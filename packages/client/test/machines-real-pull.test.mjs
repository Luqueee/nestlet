// Pulling from a controlled registry (a plain HTTP server in this test) on a real host, then
// booting the pulled image. Needs what machines-real-image-start.test.mjs needs.
import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { realClient, skip, env, qemus } from './real-support.mjs';

const archive = env.NESTLET_OCI_ARCHIVE ?? '';
const text = (/** @type {Uint8Array} */ bytes) => new TextDecoder().decode(bytes).trim();

/**
 * Serves the OCI layout of `archive` as repository `app`. `damage` may corrupt one layer.
 * @param {string} layout @param {boolean} damage
 */
async function registry(layout, damage) {
  const digestPattern = /sha256:[0-9a-f]{64}/g;
  const digest = readFileSync(join(layout, 'index.json'), 'utf8').match(digestPattern)?.[0] ?? '';
  const blob = (/** @type {string} */ id) => join(layout, 'blobs/sha256', id.slice(7));
  // The manifest lists its config first, then the layers.
  const layers = new Set(readFileSync(blob(digest), 'utf8').match(digestPattern)?.slice(1));
  /** @type {string[]} */
  const seen = [];
  /** @param {string | undefined} wanted */
  const content = (wanted) => {
    if (!wanted?.startsWith('sha256:')) return undefined;
    try {
      const body = readFileSync(blob(wanted));
      return damage && layers.has(wanted)
        ? Buffer.concat([body.subarray(0, -1), Buffer.from('x')])
        : body;
    } catch {
      return undefined;
    }
  };
  const server = createServer((request, response) => {
    seen.push(request.url ?? '');
    const found = /^\/v2\/app\/(manifests|blobs)\/(.+)$/.exec(request.url ?? '');
    const body = content(found?.[1] === 'manifests' && found[2] === '1.0' ? digest : found?.[2]);
    if (body) response.writeHead(200, { 'content-length': body.length }).end(body);
    else response.writeHead(404).end();
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', () => resolve(undefined)));
  const address = server.address();
  const port = typeof address === 'object' && address ? address.port : 0;
  return { name: `127.0.0.1:${port}`, digest, seen, close: () => server.close() };
}

await test(
  'pulls from a permitted registry, refuses damage, and boots the pulled image',
  { skip: skip || (archive ? false : 'NESTLET_OCI_ARCHIVE is not set') },
  async () => {
    const dir = mkdtempSync(join(tmpdir(), 'nestlet-pull-'));
    const layout = join(dir, 'layout');
    execFileSync('mkdir', [layout]);
    execFileSync('tar', ['-xf', archive, '-C', layout]);
    const good = await registry(layout, false);
    const bad = await registry(layout, true);
    const client = realClient(1, {
      registries: [
        { name: good.name, insecureHttp: true },
        { name: bad.name, insecureHttp: true },
      ],
    });
    try {
      const { machines } = client;
      // A damaged layer is refused and leaves nothing behind.
      await assert.rejects(machines.pullImage(`${bad.name}/app:1.0`), {
        kind: 'image-verification-failed',
      });
      assert.deepEqual(await machines.listImages(), []);
      // An unknown image and an unpermitted registry are told apart.
      await assert.rejects(machines.pullImage(`${good.name}/app:missing`), {
        kind: 'image-not-found-in-registry',
      });
      const before = good.seen.length;
      await assert.rejects(machines.pullImage('ghcr.io/other/app:1'), {
        kind: 'registry-not-permitted',
      });
      assert.equal(good.seen.length, before);
      // The good pull is pinned by digest and tagged by its reference.
      const image = await machines.pullImage(`${good.name}/app:1.0`);
      assert.equal(image.digest, good.digest);
      assert.deepEqual(image.tags, [`${good.name}/app:1.0`]);
      const again = await machines.pullImage(`${good.name}/app@${good.digest}`);
      assert.equal(again.digest, image.digest);
      // The pulled image runs, like a loaded one.
      const machine = await machines.builder().image(image).start();
      const out = await machine.exec(['/workload', 'pulled']);
      assert.equal(text(out.stdout), 'oci fixture workload pulled');
      await assert.rejects(machines.removeImage(image.digest), { kind: 'image-in-use' });
      await machine.destroy();
      await machines.removeImage(image.digest);
      assert.deepEqual(await machines.listImages(), []);
    } finally {
      await client.close();
      good.close();
      bad.close();
      rmSync(dir, { recursive: true, force: true });
    }
    assert.equal(qemus(), 0);
  },
);

await test(
  'pulls a public image through Docker Hub: token host, CDN redirect and platform index',
  { skip: skip || (env.NESTLET_PUBLIC_PULL ? false : 'NESTLET_PUBLIC_PULL is not set') },
  async () => {
    const client = realClient(1, {
      registries: [
        {
          name: 'docker.io',
          endpoint: 'registry-1.docker.io',
          tokenHosts: ['auth.docker.io'],
        },
      ],
    });
    try {
      const { machines } = client;
      const image = await machines.pullImage('docker.io/library/alpine:3.20');
      assert.deepEqual(image.tags, ['docker.io/library/alpine:3.20']);
      const detail = await machines.inspectImage(image);
      assert.equal(detail.image.os, 'linux');
      assert.ok(detail.layers.length >= 1);
      await machines.removeImage(image.digest);
    } finally {
      await client.close();
    }
  },
);
