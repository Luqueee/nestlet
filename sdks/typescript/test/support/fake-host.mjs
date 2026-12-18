// A real `nestlet-host` with placeholder guest assets (an install-shaped `XDG_DATA_HOME`) and a
// stand-in for QEMU that runs `tool`, so no guest boots. Used by the fake conformance host.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { access, chmod, mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';

/** The version of a host binary, which names its `guest/<version>/` directory. @param {string} bin */
function hostVersion(bin) {
  return execFileSync(bin, ['--version'], { encoding: 'utf8' }).trim().split(' ')[1];
}

/** @typedef {{ socket: string, child: import('node:child_process').ChildProcess, stop(): Promise<void> }} FakeHost */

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
 * @param {Record<string, unknown>} [extra] host configuration beyond the store and placeholder
 *   firmware (bridges, limits, registries)
 * @returns {Promise<FakeHost>}
 */
export async function startFakeHost(bin, tool, extra) {
  const dir = await mkdtemp(join(tmpdir(), 'nh-'));
  const guest = join(dir, 'data/nestlet/guest', hostVersion(bin));
  await mkdir(guest, { recursive: true });
  for (const name of ['kernel', 'initramfs.cpio.gz', 'boot.qcow2', 'blank.qcow2'])
    await writeFile(join(guest, name), 'x');
  for (const name of ['ovmf-code', 'ovmf-vars']) await writeFile(join(dir, name), 'x');
  await mkdir(join(dir, 'cache'));
  const fake = join(dir, 'tool');
  await writeFile(fake, `#!/bin/sh\n${tool}\n`);
  await chmod(fake, 0o755);
  const config = join(dir, 'host.json');
  await writeFile(config, JSON.stringify(hostJson(dir, fake, extra)));
  const child = spawn(bin, [config], {
    stdio: 'ignore',
    detached: true,
    env: { ...process.env, XDG_DATA_HOME: join(dir, 'data') },
  });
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

/** The host's JSON over the placeholder files of `dir`. @param {string} dir @param {string} tool @param {Record<string, unknown> | undefined} extra */
function hostJson(dir, tool, extra) {
  return {
    socket: join(dir, 'h.sock'),
    cache_dir: join(dir, 'cache'),
    backend: { kind: 'qemu', qemu: tool, qemu_img: tool },
    store: join(dir, 'system-disks'),
    firmware: { code: join(dir, 'ovmf-code'), vars_template: join(dir, 'ovmf-vars') },
    ...extra,
    lease_ms: 1000,
  };
}
