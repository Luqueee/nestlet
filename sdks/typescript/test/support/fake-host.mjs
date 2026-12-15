// A real `nestlet-host` with placeholder assets and a stand-in for QEMU that runs `tool`, so no
// guest boots. Used by test/real/host.test.mjs through the `fakeHost` value.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { gzipSync } from 'node:zlib';
import { access, chmod, mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';

/** @typedef {{ socket: string, child: import('node:child_process').ChildProcess, stop(): Promise<void> }} FakeHost */

/** @param {Buffer} bytes */
const sha = (bytes) => createHash('sha256').update(bytes).digest('hex');

/**
 * A valid single-layer linux/amd64 OCI layout whose layer is an empty tar.
 * @param {string} root
 */
export async function ociLayout(root) {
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

/**
 * @param {import('node:child_process').ChildProcess} child
 * @param {string} socket
 */
async function socketAppears(child, socket) {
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
}

/**
 * @param {string} bin the built nestlet-host
 * @param {string} tool shell body of the QEMU stand-in
 * @param {Record<string, unknown>} [system] the host's `system` section beyond its store and placeholder
 *   firmware (bridges, limits, registries); absent: the host serves no machines
 * @returns {Promise<FakeHost>}
 */
export async function startFakeHost(bin, tool, system) {
  const dir = await mkdtemp(join(tmpdir(), 'nh-'));
  for (const name of ['kernel', 'initramfs', 'boot', 'blank', 'ovmf-code', 'ovmf-vars'])
    await writeFile(join(dir, name), 'x');
  await mkdir(join(dir, 'cache'));
  await mkdir(join(dir, 'empty'));
  await ociLayout(join(dir, 'image'));
  const fake = join(dir, 'tool');
  await writeFile(fake, `#!/bin/sh\n${tool}\n`);
  await chmod(fake, 0o755);
  const config = join(dir, 'host.json');
  await writeFile(config, JSON.stringify(hostJson(dir, fake, system)));
  const child = spawn(bin, [config], { stdio: 'ignore', detached: true });
  const socket = join(dir, 'h.sock');
  await socketAppears(child, socket);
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

/** The host's JSON over the placeholder files of `dir`. @param {string} dir @param {string} tool @param {Record<string, unknown> | undefined} system */
function hostJson(dir, tool, system) {
  return {
    socket: join(dir, 'h.sock'),
    assets: {
      kernel: join(dir, 'kernel'),
      initramfs: join(dir, 'initramfs'),
      boot_image: join(dir, 'boot'),
      blank_disk: join(dir, 'blank'),
      cache_dir: join(dir, 'cache'),
    },
    backend: { kind: 'qemu', qemu: tool, qemu_img: tool },
    images: { img: join(dir, 'image'), empty: join(dir, 'empty') },
    ...(system && {
      system: {
        store: join(dir, 'system-disks'),
        firmware: { code: join(dir, 'ovmf-code'), vars_template: join(dir, 'ovmf-vars') },
        ...system,
      },
    }),
    lease_ms: 1000,
    max_records: 8,
    max_active: 2,
  };
}
