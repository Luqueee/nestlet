// Shared by the real-host tests (test/real, run through Tinfra); tinfra.config.ts wires them.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { connect } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { createNestletClient } from '../../dist/index.js';

/**
 * The environment of the real tests, read once by the `lab` value of tinfra.config.ts.
 * @typedef {{
 *   hostBin: string, dataHome: string, cacheDir: string, systemDiskStore: string, systemDiskId: string,
 *   ovmfCode: string, ovmfVars: string,
 * }} Lab
 */

/** @typedef {import('../../dist/index.js').NestletClient} RealClient */

/** @param {import('../../dist/index.js').Machine} machine @param {string} command */
export const run = async (machine, command) => {
  const result = await machine.exec(command);
  assert.equal(result.exitCode, 0);
  return new TextDecoder().decode(result.stdout).trim();
};

/**
 * The SSH host key appears when ssh.service starts, which may be after the agent is ready.
 * @param {import('../../dist/index.js').Machine} machine
 */
export const hostKey = (machine) =>
  run(
    machine,
    'for i in $(seq 60); do [ -s /etc/ssh/ssh_host_ed25519_key.pub ] && break; sleep 1; done; cat /etc/ssh/ssh_host_ed25519_key.pub',
  );

/** @param {import('../../dist/index.js').Machine} machine */
export const identity = async (machine) =>
  `${await run(machine, 'cat /etc/machine-id')} ${await hostKey(machine)}`;

/**
 * A real host with `extra` host configuration fields (snake_case, as in `host.json`), started
 * here and stopped by the client's `close()`. The guest comes from `lab.dataHome` (an
 * install-shaped `XDG_DATA_HOME`).
 * @param {Lab} lab
 * @param {number} maxMachines
 * @param {Record<string, unknown>} [extra]
 * @returns {Promise<RealClient>}
 */
export async function realClient(lab, maxMachines, extra = {}) {
  const dir = await mkdtemp(join(tmpdir(), 'nestlet-real-'));
  const socket = join(dir, 'host.sock');
  const config = join(dir, 'host.json');
  await writeFile(config, JSON.stringify(hostConfig(lab, socket, maxMachines, extra)));
  const host = spawn(lab.hostBin, [config], {
    stdio: 'ignore',
    env: { ...process.env, XDG_DATA_HOME: lab.dataHome },
  });
  const exited = once(host, 'exit');
  const stopHost = async () => {
    host.kill('SIGTERM');
    await exited;
    await rm(dir, { recursive: true, force: true });
  };
  try {
    for (let tries = 0; ; tries++) {
      if (host.exitCode !== null) throw new Error('the real host exited during startup');
      if (tries > 200) throw new Error('the real host did not listen in 20 s');
      if (await accepts(socket)) break;
      await delay(100);
    }
  } catch (error) {
    await stopHost();
    throw error;
  }
  const client = createNestletClient({ socketPath: socket });
  return new Proxy(client, {
    get(target, key) {
      if (key === 'close')
        return async () => {
          try {
            await target.close();
          } finally {
            await stopHost();
          }
        };
      /** @type {unknown} */
      const value = Reflect.get(target, key, target);
      return typeof value === 'function'
        ? (/** @type {unknown[]} */ ...args) => {
            /** @type {unknown} */
            const result = Reflect.apply(value, target, args);
            return result;
          }
        : value;
    },
  });
}

/** @param {string} path */
function accepts(path) {
  return new Promise((resolve) => {
    const socket = connect({ path });
    socket.once('connect', () => {
      socket.destroy();
      resolve(true);
    });
    socket.once('error', () => resolve(false));
  });
}

/**
 * The JSON a real host reads: the system disk store, the firmware, the limits and `extra`.
 * @param {Lab} lab
 * @param {string} socket where the host listens
 * @param {number} maxMachines
 * @param {Record<string, unknown>} [extra] more fields of `host.json`
 */
export function hostConfig(lab, socket, maxMachines, extra = {}) {
  return {
    socket,
    cache_dir: lab.cacheDir,
    store: lab.systemDiskStore,
    firmware: { code: lab.ovmfCode, vars_template: lab.ovmfVars },
    max_machines: maxMachines,
    lease_ms: 3000,
    ...extra,
  };
}
