// Shared by the opt-in tests that run against a real host. Nothing here runs without the
// environment the tests name.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { existsSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createNestletClient } from '../dist/index.js';

export const env = process.env;
export const skip =
  env.NESTLET_SYSTEM_DISK_STORE && env.NESTLET_SYSTEM_DISK_ID
    ? false
    : 'NESTLET_SYSTEM_DISK_STORE and NESTLET_SYSTEM_DISK_ID are not set';

/** @param {string} name */
export function need(name) {
  const value = env[name];
  if (!value) throw new Error(`${name} must be set`);
  return value;
}

/** @param {import('../dist/index.js').Machine} machine @param {string} command */
export const run = async (machine, command) => {
  const result = await machine.exec(command);
  assert.equal(result.exitCode, 0);
  return new TextDecoder().decode(result.stdout).trim();
};

/**
 * The SSH host key appears when ssh.service starts, which may be after the agent is ready.
 * @param {import('../dist/index.js').Machine} machine
 */
export const hostKey = (machine) =>
  run(
    machine,
    'for i in $(seq 60); do [ -s /etc/ssh/ssh_host_ed25519_key.pub ] && break; sleep 1; done; cat /etc/ssh/ssh_host_ed25519_key.pub',
  );

/** @param {import('../dist/index.js').Machine} machine */
export const identity = async (machine) =>
  `${await run(machine, 'cat /etc/machine-id')} ${await hostKey(machine)}`;

/** QEMU processes on this host; the suite assumes it owns them. */
export const qemus = () => {
  try {
    return Number(execFileSync('pgrep', ['-c', 'qemu-system'], { encoding: 'utf8' }));
  } catch {
    return 0; // pgrep exits 1 when nothing matches
  }
};

/**
 * @param {number} maxMachines
 * @param {{ registries?: import('../dist/index.js').RegistryPolicy[] }} [extra]
 */
export function realClient(maxMachines, extra = {}) {
  return createNestletClient({
    host: {
      executable: need('NESTLET_HOST_BIN'),
      assets: {
        kernel: need('NESTLET_KERNEL'),
        initramfs: need('NESTLET_INITRAMFS'),
        bootImage: need('NESTLET_BOOT_IMAGE'),
        blankDisk: need('NESTLET_BLANK_DISK'),
        cacheDir: need('NESTLET_CACHE_DIR'),
      },
      backend: { kind: 'qemu' },
      images: { image: need('NESTLET_IMAGE_DIR') },
      system: {
        store: need('NESTLET_SYSTEM_DISK_STORE'),
        firmware: { code: need('NESTLET_OVMF_CODE'), varsTemplate: need('NESTLET_OVMF_VARS') },
        maxMachines,
        ...extra,
      },
    },
  });
}

/**
 * A real host process of its own, so a test can hand its socket to code that opens one by
 * `NESTLET_SOCKET`. Same assets and system configuration as `realClient`.
 * @param {number} maxMachines
 * @param {Record<string, unknown>} [system] more fields of the host's `system` section
 */
export async function startHost(maxMachines, system = {}) {
  const directory = mkdtempSync(join(tmpdir(), 'nestlet-host-'));
  const socket = join(directory, 'host.sock');
  const config = join(directory, 'host.json');
  writeFileSync(
    config,
    JSON.stringify({
      socket,
      assets: {
        kernel: need('NESTLET_KERNEL'),
        initramfs: need('NESTLET_INITRAMFS'),
        boot_image: need('NESTLET_BOOT_IMAGE'),
        blank_disk: need('NESTLET_BLANK_DISK'),
        cache_dir: need('NESTLET_CACHE_DIR'),
      },
      backend: { kind: 'qemu' },
      images: { image: need('NESTLET_IMAGE_DIR') },
      system: {
        store: need('NESTLET_SYSTEM_DISK_STORE'),
        firmware: { code: need('NESTLET_OVMF_CODE'), vars_template: need('NESTLET_OVMF_VARS') },
        max_machines: maxMachines,
        ...system,
      },
      lease_ms: 3000,
      max_records: 128,
      max_active: 16,
    }),
    { mode: 0o600 },
  );
  const child = spawn(need('NESTLET_HOST_BIN'), [config], { stdio: 'ignore' });
  for (let waited = 0; !existsSync(socket); waited += 50) {
    if (waited > 20_000 || child.exitCode !== null) throw new Error('the host did not start');
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  return {
    socket,
    async close() {
      child.kill('SIGTERM');
      await new Promise((resolve) =>
        child.exitCode === null ? child.once('exit', resolve) : resolve(undefined),
      );
      rmSync(directory, { recursive: true, force: true });
    },
  };
}
