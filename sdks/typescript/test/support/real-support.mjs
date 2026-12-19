// Shared by the real-host tests (test/real, run through Tinfra); tinfra.config.ts wires them.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { link, mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { connect } from 'node:net';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { createNestletClient } from '../../dist/index.js';

/**
 * The environment of the real tests, read once by the `lab` value of tinfra.config.ts.
 * @typedef {{
 *   hostBin: string, dataHome: string, cacheDir: string, systemDiskStore: string, systemDiskId: string,
 *   ovmfCode: string, ovmfVars: string,
 * }} Lab
 */

/** @typedef {import('../../dist/index.js').NestletClient & { storePath: string, disconnect: () => Promise<void> }} RealClient */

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
 * A fresh store for one host, so that images, volumes, snapshots and build cache never outlive
 * it: only the system disks `diskIds` of the lab store are hard-linked into it (the host never
 * follows symlinks). Hard links need one file system, so it lives next to the lab store, with a
 * short path because QEMU control sockets are created under it. `tmp` is the host's TMPDIR: the
 * host publishes cached images by hard link, so it must share the file system of `cacheDir`.
 * @param {string} labStore
 * @param {(string | undefined)[]} diskIds
 * @returns {Promise<{ path: string, tmp: string, remove: () => Promise<void> }>}
 */
export async function isolatedStore(labStore, diskIds) {
  const path = await mkdtemp(join(dirname(labStore), '.real-'));
  try {
    await mkdir(join(path, 'disks'));
    await mkdir(join(path, 'tmp'), { mode: 0o700 });
    const files = [...new Set(diskIds)].flatMap((id) =>
      id === undefined ? [] : [`${id}.qcow2`, `${id}.json`],
    );
    for (const file of files) await link(join(labStore, 'disks', file), join(path, 'disks', file));
  } catch (error) {
    await rm(path, { recursive: true, force: true });
    throw error;
  }
  return { path, tmp: join(path, 'tmp'), remove: () => rm(path, { recursive: true, force: true }) };
}

/**
 * A real host with `extra` host configuration fields (snake_case, as in `host.json`), started
 * here and stopped by the client's `close()`. The guest comes from `lab.dataHome` (an
 * install-shaped `XDG_DATA_HOME`).
 * @param {Lab} lab
 * @param {number} maxMachines
 * @param {{ build?: { disk_id?: string } } & Record<string, unknown>} [extra]
 * @returns {Promise<RealClient>}
 */
export async function realClient(lab, maxMachines, extra = {}) {
  const dir = await mkdtemp(join(tmpdir(), 'nestlet-real-'));
  const socket = join(dir, 'host.sock');
  const config = join(dir, 'host.json');
  const store = await isolatedStore(lab.systemDiskStore, [lab.systemDiskId, extra.build?.disk_id]);
  await writeFile(
    config,
    JSON.stringify({ ...hostConfig(lab, socket, maxMachines, extra), store: store.path }),
  );
  const host = spawn(lab.hostBin, [config], {
    stdio: 'ignore',
    env: { ...process.env, XDG_DATA_HOME: lab.dataHome, TMPDIR: store.tmp },
  });
  const exited = once(host, 'exit');
  const stopHost = async () => {
    host.kill('SIGTERM');
    await exited;
    await rm(dir, { recursive: true, force: true });
    await store.remove();
  };
  try {
    await listening(host, socket);
  } catch (error) {
    await stopHost();
    throw error;
  }
  return withHandles(createNestletClient({ socketPath: socket }), store.path, stopHost);
}

/**
 * `client` plus `storePath`, `disconnect` (the connection only: the host keeps running, for a
 * test that watches what it does next) and a `close` that also stops the host.
 * @param {import('../../dist/index.js').NestletClient} client
 * @param {string} storePath
 * @param {() => Promise<void>} stopHost
 * @returns {RealClient}
 */
function withHandles(client, storePath, stopHost) {
  return new Proxy(client, {
    get(target, key) {
      if (key === 'storePath') return storePath;
      if (key === 'disconnect') return () => target.close();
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

/** @param {import('node:child_process').ChildProcess} host @param {string} socket */
async function listening(host, socket) {
  for (let tries = 0; ; tries++) {
    if (host.exitCode !== null) throw new Error('the real host exited during startup');
    if (tries > 200) throw new Error('the real host did not listen in 20 s');
    if (await accepts(socket)) return;
    await delay(100);
  }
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
