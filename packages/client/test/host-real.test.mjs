// Runs the client against the built `nestlet-host` through a borrowed socket. No guest boots:
// the host gets placeholder assets and a stand-in for QEMU that fails or hangs.
import test from 'node:test';
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { gzipSync } from 'node:zlib';
import { access, chmod, mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { createNestletClient } from '../dist/index.js';
import { HostRpcError } from '../dist/rpc/connection.js';

const bin = process.env.NESTLET_HOST_BIN;
if (process.env.NESTLET_REQUIRE_REAL_HOST === '1') {
  const found = bin
    ? await access(bin).then(
        () => true,
        () => false,
      )
    : false;
  if (!found) throw new Error(`NESTLET_HOST_BIN must name the built nestlet-host (got ${bin})`);
}
const skip = bin ? false : 'NESTLET_HOST_BIN is not set';
const workload = { imageId: 'img', argv: ['/x'], guestTcpPort: 8080 };
const INVALID_ARGUMENT = 3;

/** @param {Buffer} bytes */
const sha = (bytes) => createHash('sha256').update(bytes).digest('hex');

/**
 * A valid single-layer linux/amd64 OCI layout whose layer is an empty tar.
 * @param {string} root
 */
async function ociLayout(root) {
  const blobs = join(root, 'blobs', 'sha256');
  await mkdir(blobs, { recursive: true });
  const put = async (/** @type {Buffer} */ bytes) => {
    await writeFile(join(blobs, sha(bytes)), bytes);
    return { digest: `sha256:${sha(bytes)}`, size: bytes.length };
  };
  const tar = Buffer.alloc(1024);
  const layer = await put(gzipSync(tar));
  const config = await put(
    Buffer.from(
      JSON.stringify({
        architecture: 'amd64',
        os: 'linux',
        config: {},
        rootfs: { type: 'layers', diff_ids: [`sha256:${sha(tar)}`] },
      }),
    ),
  );
  const manifest = await put(
    Buffer.from(
      JSON.stringify({
        schemaVersion: 2,
        mediaType: 'application/vnd.oci.image.manifest.v1+json',
        config: { mediaType: 'application/vnd.oci.image.config.v1+json', ...config },
        layers: [{ mediaType: 'application/vnd.oci.image.layer.v1.tar+gzip', ...layer }],
      }),
    ),
  );
  await writeFile(join(root, 'oci-layout'), '{"imageLayoutVersion":"1.0.0"}');
  const entry = {
    mediaType: 'application/vnd.oci.image.manifest.v1+json',
    ...manifest,
    platform: { architecture: 'amd64', os: 'linux' },
  };
  await writeFile(
    join(root, 'index.json'),
    JSON.stringify({ schemaVersion: 2, manifests: [entry] }),
  );
}

/** @param {string} tool shell body of the QEMU stand-in */
async function startHost(tool) {
  assert.ok(bin);
  const dir = await mkdtemp(join(tmpdir(), 'nh-'));
  for (const name of ['kernel', 'initramfs', 'boot', 'blank'])
    await writeFile(join(dir, name), 'x');
  await mkdir(join(dir, 'cache'));
  await mkdir(join(dir, 'empty'));
  await ociLayout(join(dir, 'image'));
  const fake = join(dir, 'tool');
  await writeFile(fake, `#!/bin/sh\n${tool}\n`);
  await chmod(fake, 0o755);
  const socket = join(dir, 'h.sock');
  const config = join(dir, 'host.json');
  await writeFile(
    config,
    JSON.stringify({
      socket,
      assets: {
        kernel: join(dir, 'kernel'),
        initramfs: join(dir, 'initramfs'),
        boot_image: join(dir, 'boot'),
        blank_disk: join(dir, 'blank'),
        cache_dir: join(dir, 'cache'),
      },
      backend: { kind: 'qemu', qemu: fake, qemu_img: fake },
      images: { img: join(dir, 'image'), empty: join(dir, 'empty') },
      lease_ms: 1000,
      max_records: 8,
      max_active: 2,
    }),
  );
  const child = spawn(bin, [config], { stdio: 'ignore', detached: true });
  const deadline = Date.now() + 5000;
  while (
    !(await access(socket).then(
      () => true,
      () => false,
    ))
  ) {
    assert.equal(child.exitCode, null, 'nestlet-host exited during startup');
    assert.ok(Date.now() < deadline, 'nestlet-host did not create its socket');
    await sleep(25);
  }
  return {
    socket,
    child,
    async stop() {
      if (child.pid) {
        try {
          process.kill(-child.pid, 'SIGKILL'); // the stand-in may be a child of the host
        } catch {}
      }
      await rm(dir, { recursive: true, force: true });
    },
  };
}

/**
 * @param {string} tool
 * @param {(host: { socket: string, child: import('node:child_process').ChildProcess }) => Promise<unknown>} body
 */
async function withHost(tool, body) {
  const host = await startHost(tool);
  try {
    await body(host);
  } finally {
    await host.stop();
  }
}

/** @param {import('@nestlet/client').NestletClient} client */
async function unknownImage(client) {
  return assert.rejects(
    client.acquire({ ...workload, imageId: 'missing' }),
    (error) => error instanceof HostRpcError && error.code === INVALID_ARGUMENT,
  );
}

await test('an unknown image is an invalid-argument host error', { skip, timeout: 20_000 }, () =>
  withHost('exit 1', async (host) => {
    const client = createNestletClient({ socketPath: host.socket });
    try {
      await unknownImage(client);
    } finally {
      await client.close();
    }
  }),
);

await test(
  'a start that fails in the host reports its failure kind and releases',
  { skip, timeout: 30_000 },
  () =>
    withHost('exit 1', async (host) => {
      const client = createNestletClient({ socketPath: host.socket });
      try {
        const lease = await client.acquire(workload);
        await assert.rejects(lease.failed, /host reported preparation/);
        assert.equal(lease.status.primaryFailure, 'preparation');
        await lease.release();
        assert.equal(lease.status.state, 'released');
        assert.equal(host.child.exitCode, null, 'a failed workspace must not stop the host');
      } finally {
        await client.close();
      }
    }),
);

await test(
  'a host that dies mid-lease fails the lease and close reports the unconfirmed release',
  { skip, timeout: 60_000 },
  () =>
    withHost('exec sleep 30', async (host) => {
      const client = createNestletClient({ socketPath: host.socket });
      const lease = await client.acquire(workload);
      await sleep(1500); // longer than the lease, so renewal is what keeps it alive
      assert.equal(lease.status.state, 'starting');
      assert.ok(host.child.pid);
      process.kill(-host.child.pid, 'SIGKILL');
      await assert.rejects(
        Promise.race([lease.failed, sleep(10_000, undefined, { ref: false }).then(() => 'hung')]),
        /Workspace/,
      );
      // Release cannot be confirmed with the host gone: close retries for up to 15 s, then names the lease.
      const outcome = await Promise.race([
        client.close().then(
          () => 'closed',
          (/** @type {unknown} */ error) => error,
        ),
        sleep(30_000, undefined, { ref: false }).then(() => 'hung'),
      ]);
      assert.ok(outcome instanceof AggregateError, `close ended as ${String(outcome)}`);
      assert.ok(
        outcome.errors.some((error) =>
          String(error.message).includes(`Workspace release unconfirmed (${lease.id}`),
        ),
      );
    }),
);

await test('an aborted acquire rejects and leaves the host usable', { skip, timeout: 20_000 }, () =>
  withHost('exec sleep 30', async (host) => {
    const client = createNestletClient({ socketPath: host.socket });
    try {
      const controller = new AbortController();
      const pending = client.acquire(workload, { signal: controller.signal });
      controller.abort();
      await assert.rejects(
        pending,
        (error) => error instanceof Error && error.name === 'AbortError',
      );
      await unknownImage(client);
    } finally {
      await client.close();
    }
  }),
);

await test('closing a client never stops a borrowed host', { skip, timeout: 20_000 }, () =>
  withHost('exit 1', async (host) => {
    const first = createNestletClient({ socketPath: host.socket });
    await unknownImage(first);
    await first.close();
    assert.equal(host.child.exitCode, null);
    const second = createNestletClient({ socketPath: host.socket });
    try {
      await unknownImage(second);
    } finally {
      await second.close();
    }
  }),
);

await test(
  'a required but missing host binary fails and names the variable',
  { timeout: 20_000 },
  () => {
    const result = spawnSync(process.execPath, [new URL(import.meta.url).pathname], {
      env: {
        ...process.env,
        NESTLET_HOST_BIN: '/missing/nestlet-host',
        NESTLET_REQUIRE_REAL_HOST: '1',
      },
      encoding: 'utf8',
    });
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /NESTLET_HOST_BIN/);
  },
);
