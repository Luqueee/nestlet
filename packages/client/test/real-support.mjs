// Shared by the real-host tests (test/real, run through Tinfra); tinfra.config.ts wires them.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createNestletClient } from '../dist/index.js';

/**
 * The environment of the real tests, read once by the `lab` value of tinfra.config.ts.
 * @typedef {{
 *   hostBin: string, kernel: string, initramfs: string, bootImage: string, blankDisk: string,
 *   cacheDir: string, imageDir: string, systemDiskStore: string, systemDiskId: string,
 *   ovmfCode: string, ovmfVars: string,
 * }} Lab
 */

/** @typedef {import('../dist/index.js').NestletClient} RealClient */
/** @typedef {{ socket: string, close(): Promise<void> }} RealHost */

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

/**
 * @param {Lab} lab
 * @param {number} maxMachines
 * @param {Partial<import('../dist/index.js').SystemOptions>} [extra]
 * @returns {RealClient}
 */
export function realClient(lab, maxMachines, extra = {}) {
  return createNestletClient({
    host: {
      executable: lab.hostBin,
      assets: {
        kernel: lab.kernel,
        initramfs: lab.initramfs,
        bootImage: lab.bootImage,
        blankDisk: lab.blankDisk,
        cacheDir: lab.cacheDir,
      },
      backend: { kind: 'qemu' },
      images: { image: lab.imageDir },
      system: {
        store: lab.systemDiskStore,
        firmware: { code: lab.ovmfCode, varsTemplate: lab.ovmfVars },
        maxMachines,
        ...extra,
      },
    },
  });
}

/**
 * A real host process of its own, so a test can hand its socket to code that opens one by
 * `NESTLET_SOCKET`. Same assets and system configuration as `realClient`.
 * @param {Lab} lab
 * @param {number} maxMachines
 * @param {Record<string, unknown>} [system] more fields of the host's `system` section
 * @returns {Promise<RealHost>}
 */
export async function startHost(lab, maxMachines, system = {}) {
  const directory = mkdtempSync(join(tmpdir(), 'nestlet-host-'));
  const socket = join(directory, 'host.sock');
  const config = join(directory, 'host.json');
  writeFileSync(
    config,
    JSON.stringify({
      socket,
      assets: {
        kernel: lab.kernel,
        initramfs: lab.initramfs,
        boot_image: lab.bootImage,
        blank_disk: lab.blankDisk,
        cache_dir: lab.cacheDir,
      },
      backend: { kind: 'qemu' },
      images: { image: lab.imageDir },
      system: {
        store: lab.systemDiskStore,
        firmware: { code: lab.ovmfCode, vars_template: lab.ovmfVars },
        max_machines: maxMachines,
        ...system,
      },
      lease_ms: 3000,
      max_records: 128,
      max_active: 16,
    }),
    { mode: 0o600 },
  );
  const child = spawn(lab.hostBin, [config], { stdio: 'ignore' });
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
