// Both host kinds start fresh for each scenario: fake uses a QEMU stand-in, real uses the VM lab.
import { spawn } from 'node:child_process';
import type { ChildProcess } from 'node:child_process';
import { once } from 'node:events';
import { existsSync, mkdirSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { access, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { startFakeHost } from '../support/fake-host.mjs';
import { hostConfig } from '../support/real-support.mjs';
import type { Lab } from '../support/real-support.mjs';

export type SystemLimits = { max_machines?: number; faults?: unknown } & Record<string, unknown>;

export type RunningHost = {
  socket: string;
  fixtures: Record<string, string | undefined>;
  stop(): Promise<void>;
  restart(): Promise<void>;
};

export function faultHostBinary() {
  return process.env.NESTLET_FAULT_HOST_BIN || undefined;
}

export function hostBinary() {
  const bin =
    process.env.NESTLET_HOST_BIN ||
    resolve(import.meta.dirname, '../../../../target/debug/nestlet-host');
  if (!existsSync(bin))
    throw new Error(
      `nestlet-host not found at ${bin}: build it (cargo build -p nestlet-runtime --bin nestlet-host) or set NESTLET_HOST_BIN`,
    );
  return bin;
}

export async function startFake(bin: string, limits: SystemLimits = {}): Promise<RunningHost> {
  const host = await startFakeHost(bin, 'exit 1', {
    bridges: ['br0'],
    nat: true,
    ...limits,
  });
  return {
    socket: host.socket,
    fixtures: {},
    stop: () => host.stop(),
    restart: async () => {
      throw new Error('host.restart needs a real host');
    },
  };
}

export function engineAvailable() {
  return Boolean(process.env.NESTLET_ENGINE_DIR && process.env.NESTLET_OCI_ARCHIVE);
}

// The engine client resolves its own host, with isolated PATH and XDG directories.
export async function startEngine(): Promise<RunningHost> {
  const engine = process.env.NESTLET_ENGINE_DIR;
  if (!engine) throw new Error('NESTLET_ENGINE_DIR is required');
  const saved = { ...process.env };
  const dir = await mkdtemp(join(tmpdir(), 'nc-engine-'));
  const link = resolve(import.meta.dirname, '../../node_modules/@nestlet/engine-linux-x64');
  let linked = false;
  try {
    for (const name of ['bin', 'home', 'runtime', 'data', 'state', 'cache'])
      mkdirSync(join(dir, name));
    if (!existsSync(link)) {
      // The package an npm install makes: a package.json (what the SDK resolves) and the engine's directories.
      mkdirSync(link, { recursive: true });
      linked = true;
      writeFileSync(
        join(link, 'package.json'),
        '{"name":"@nestlet/engine-linux-x64","version":"0.0.0"}\n',
      );
      for (const name of ['bin', 'firmware', 'guest', 'share'])
        symlinkSync(join(engine, name), join(link, name));
    }
    Object.assign(process.env, {
      PATH: join(dir, 'bin'),
      HOME: join(dir, 'home'),
      XDG_RUNTIME_DIR: join(dir, 'runtime'),
      XDG_DATA_HOME: join(dir, 'data'),
      XDG_STATE_HOME: join(dir, 'state'),
      XDG_CACHE_HOME: join(dir, 'cache'),
    });
    delete process.env.NESTLET_SOCKET;
    delete process.env.NESTLET_CONFIG;
  } catch (error) {
    if (linked) rmSync(link, { recursive: true, force: true });
    await rm(dir, { recursive: true, force: true });
    throw error;
  }
  return {
    socket: '',
    fixtures: { oci_archive: saved.NESTLET_OCI_ARCHIVE },
    async stop() {
      for (const key of Object.keys(process.env)) if (!(key in saved)) delete process.env[key];
      Object.assign(process.env, saved);
      if (linked) rmSync(link, { recursive: true, force: true });
      await rm(dir, { recursive: true, force: true });
    },
    restart: async () => {
      throw new Error('host.restart needs a real host');
    },
  };
}

function readLab(): Lab {
  const names = /** @type {const} */ ({
    hostBin: 'NESTLET_HOST_BIN',
    dataHome: 'XDG_DATA_HOME',
    cacheDir: 'NESTLET_CACHE_DIR',
    systemDiskStore: 'NESTLET_SYSTEM_DISK_STORE',
    systemDiskId: 'NESTLET_SYSTEM_DISK_ID',
    ovmfCode: 'NESTLET_OVMF_CODE',
    ovmfVars: 'NESTLET_OVMF_VARS',
  });
  const missing = Object.values(names).filter((name) => !process.env[name]);
  if (missing.length > 0)
    throw new Error(`the real host needs ${missing.join(', ')} (README, "Real-host tests")`);
  const required = (key: keyof typeof names): string => {
    const value = process.env[names[key]];
    if (!value) throw new Error(`${names[key]} is required`);
    return value;
  };
  return {
    hostBin: required('hostBin'),
    dataHome: required('dataHome'),
    cacheDir: required('cacheDir'),
    systemDiskStore: required('systemDiskStore'),
    systemDiskId: required('systemDiskId'),
    ovmfCode: required('ovmfCode'),
    ovmfVars: required('ovmfVars'),
  };
}

function killGroup(pid: number) {
  try {
    process.kill(-pid, 'SIGKILL');
  } catch {
    // The group is already gone.
  }
}

async function stopHost(child: ChildProcess) {
  if (child.pid && child.exitCode === null) {
    process.kill(-child.pid, 'SIGTERM'); // the host stops its machines and exits
    // A pending timer keeps Node alive after the scenario ends: cancel it once the host exits.
    const grace = new AbortController();
    await Promise.race([
      once(child, 'exit'),
      sleep(10_000, undefined, { signal: grace.signal }).catch(() => {}),
    ]);
    grace.abort();
  }
  if (child.pid) killGroup(child.pid);
}

async function terminateHost(child: ChildProcess) {
  if (child.exitCode === null && child.signalCode === null) {
    if (child.pid) process.kill(-child.pid, 'SIGTERM');
    const grace = new AbortController();
    const timeout = sleep(10_000, 'timeout', { signal: grace.signal }).catch(() => {});
    await Promise.race([once(child, 'exit'), timeout]);
    grace.abort();
  }
  const { exitCode, signalCode } = child;
  if (child.pid) killGroup(child.pid); // whatever the host left behind
  if (exitCode !== 0)
    throw new Error(
      `nestlet-host did not exit with status 0 after SIGTERM (status ${exitCode ?? 'none'}, signal ${signalCode ?? 'none'})`,
    );
}

async function listening(child: ChildProcess, socket: string) {
  for (let waited = 0; waited < 20_000; waited += 50) {
    if (
      await access(socket).then(
        () => true,
        () => false,
      )
    )
      return;
    if (child.exitCode !== null) throw new Error('nestlet-host exited during startup');
    await sleep(50);
  }
  throw new Error('nestlet-host did not create its socket');
}

async function launchHost(hostBin: string, dir: string, socket: string, dataHome: string) {
  const started = spawn(hostBin, [join(dir, 'host.json')], {
    stdio: 'inherit',
    detached: true,
    env: { ...process.env, XDG_DATA_HOME: dataHome },
  });
  try {
    await listening(started, socket);
  } catch (error) {
    if (started.pid) killGroup(started.pid);
    throw error;
  }
  return started;
}

export async function startReal(limits: SystemLimits = {}): Promise<RunningHost> {
  const lab = readLab();
  const dir = await mkdtemp(join(tmpdir(), 'nc-'));
  const socket = join(dir, 'host.sock');
  const { max_machines: maxMachines = 4, ...rest } = limits;
  const build = process.env.NESTLET_BUILD_DISK_ID
    ? { build: { disk_id: process.env.NESTLET_BUILD_DISK_ID, memory_mib: 2048 } }
    : {};
  const config = hostConfig(lab, socket, maxMachines, { nat: true, ...build, ...rest });
  try {
    await writeFile(join(dir, 'host.json'), JSON.stringify(config));
  } catch (error) {
    await rm(dir, { recursive: true, force: true });
    throw error;
  }
  const hostBin = (limits.faults ? faultHostBinary() : undefined) || lab.hostBin;
  const launch = () => launchHost(hostBin, dir, socket, lab.dataHome);
  let child: ChildProcess;
  try {
    child = await launch();
  } catch (error) {
    await rm(dir, { recursive: true, force: true });
    throw error;
  }
  return {
    socket,
    fixtures: {
      system_disk: lab.systemDiskId,
      oci_archive: process.env.NESTLET_OCI_ARCHIVE,
      fault_host: faultHostBinary(),
    },
    async stop() {
      await stopHost(child);
      await rm(dir, { recursive: true, force: true });
    },
    async restart() {
      await terminateHost(child);
      await rm(socket, { force: true }); // else the new host's socket looks ready at once
      child = await launch();
    },
  };
}
