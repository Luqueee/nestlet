import { constants } from 'node:fs';
import { access, stat } from 'node:fs/promises';
import { isAbsolute } from 'node:path';
import type { NestletClientOptions } from '../model/core';
import type { SystemOptions } from '../model/system';
import { validRegistries } from './registries';

async function check(
  path: string,
  kind: 'file' | 'directory' | 'writable-directory' | 'executable',
) {
  if (typeof path !== 'string' || !isAbsolute(path) || path.includes('\0'))
    throw new Error('Invalid Nestlet host path');
  try {
    const info = await stat(path);
    const directory = kind === 'directory' || kind === 'writable-directory';
    if (directory ? !info.isDirectory() : !info.isFile()) throw new Error();
    const modes = {
      file: constants.R_OK,
      executable: constants.X_OK,
      directory: constants.R_OK | constants.X_OK,
      'writable-directory': constants.R_OK | constants.W_OK | constants.X_OK,
    };
    await access(path, modes[kind]);
  } catch {
    throw new Error('Invalid or inaccessible Nestlet host path');
  }
}

function validateAssets(assets: unknown): void {
  if (!assets || typeof assets !== 'object' || 'qemu' in assets || 'qemuImg' in assets)
    throw new Error('Invalid Nestlet host configuration');
}

/** What the launching process runs on; injected only by tests. */
export interface HostEnvironment {
  readonly platform: string;
  readonly arch: string;
  readonly kvm: string;
}

const processEnvironment: HostEnvironment = {
  get platform() {
    return process.platform;
  },
  get arch() {
    return process.arch;
  },
  kvm: '/dev/kvm',
};

/** Check what the selected backend needs from this host, before anything is started. */
async function requireBackendHost(
  backend: Extract<NestletClientOptions, { host: unknown }>['host']['backend'],
  environment: HostEnvironment,
): Promise<void> {
  switch (backend.kind) {
    case 'qemu':
      if (environment.platform !== 'linux' || environment.arch !== 'x64')
        throw new Error('The Nestlet qemu backend requires Linux x64');
      try {
        await access(environment.kvm, constants.R_OK | constants.W_OK);
      } catch {
        throw new Error('Nestlet requires accessible /dev/kvm (read and write)');
      }
      return;
    case 'vz':
      if (environment.platform !== 'darwin' || environment.arch !== 'arm64')
        throw new Error('The Nestlet vz backend requires macOS arm64');
      return;
    default:
      throw new Error('Invalid Nestlet host configuration');
  }
}

/** Fields only the other backend defines make a configuration ambiguous. */
function validateBackendFields(backend: object): void {
  const fields = new Set(Object.keys(backend));
  const own =
    'kind' in backend && backend.kind === 'vz' ? ['kind', 'helper'] : ['kind', 'qemu', 'qemuImg'];
  if (
    [...fields].some((field) => !own.includes(field)) ||
    ('kind' in backend &&
      backend.kind === 'vz' &&
      !('helper' in backend && typeof backend.helper === 'string'))
  )
    throw new Error('Invalid Nestlet host configuration');
}

function validNames(bridges: unknown): boolean {
  return (
    bridges === undefined ||
    (Array.isArray(bridges) && bridges.every((name) => typeof name === 'string' && name !== ''))
  );
}

function validMachines(count: number | undefined): boolean {
  return count === undefined || (Number.isInteger(count) && count >= 1);
}

function validLimits(host: Extract<NestletClientOptions, { host: unknown }>['host']): boolean {
  const { leaseMs, maxRecords, maxActive } = host;
  return [leaseMs, maxRecords, maxActive].every(
    (value) => value === undefined || (Number.isSafeInteger(value) && value >= 1),
  );
}

function validBridgeAndBytes(system: Partial<SystemOptions>): boolean {
  const { bridges, defaultBridge, nat, maxVolumeBytes, volumeQuotaBytes, maxArchiveBytes } = system;
  return (
    (defaultBridge === undefined || (bridges?.includes(defaultBridge) ?? false)) &&
    (nat === undefined || typeof nat === 'boolean') &&
    [maxVolumeBytes, volumeQuotaBytes, maxArchiveBytes].every(
      (value) => value === undefined || (Number.isSafeInteger(value) && value >= 1),
    )
  );
}

function validBuild(build: SystemOptions['build']): boolean {
  return build === undefined || (typeof build.diskId === 'string' && build.diskId !== '');
}

function validSystem(system: unknown, backend: string): system is SystemOptions {
  if (backend !== 'qemu' || !system || typeof system !== 'object') return false;
  const { bridges, maxMachines, firmware, registries, build } = system as Partial<SystemOptions>;
  return (
    !!firmware &&
    typeof firmware === 'object' &&
    validNames(bridges) &&
    validRegistries(registries) &&
    validBuild(build) &&
    validMachines(maxMachines) &&
    validBridgeAndBytes(system)
  );
}

/** Validates the machine section and returns the checks of the paths it names. */
function systemChecks(system: unknown, backend: string): Promise<void>[] {
  if (system === undefined) return [];
  if (!validSystem(system, backend)) throw new Error('Invalid Nestlet host configuration');
  const { store, firmware } = system;
  return [
    check(store, 'directory'),
    check(firmware.code, 'file'),
    check(firmware.varsTemplate, 'file'),
  ];
}

export async function validate(
  host: Extract<NestletClientOptions, { host: unknown }>['host'],
  environment: HostEnvironment = processEnvironment,
): Promise<void> {
  if (
    !host ||
    !host.backend ||
    typeof host.backend !== 'object' ||
    !validLimits(host) ||
    !host.images ||
    Object.entries(host.images).length === 0 ||
    Object.keys(host.images).some((id) => !id || Buffer.byteLength(id) > 128)
  )
    throw new Error('Invalid Nestlet host configuration');
  validateAssets(host.assets);
  validateBackendFields(host.backend);
  await requireBackendHost(host.backend, environment);
  const { assets, backend } = host;
  const system = systemChecks(host.system, backend.kind);
  const tools = backend.kind === 'vz' ? [backend.helper] : [backend.qemu, backend.qemuImg];
  await Promise.all([
    check(host.executable, 'executable'),
    ...[assets.kernel, assets.initramfs, assets.bootImage, assets.blankDisk].map((path) =>
      check(path, 'file'),
    ),
    check(assets.cacheDir, 'writable-directory'),
    ...[...tools, assets.mkfsExt4]
      .filter((path): path is string => path !== undefined)
      .map((path) => check(path, 'executable')),
    ...Object.values(host.images).map((path) => check(path, 'directory')),
    ...system,
  ]);
}
