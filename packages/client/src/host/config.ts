import { constants } from 'node:fs';
import { access, stat } from 'node:fs/promises';
import { isAbsolute } from 'node:path';
import type { NestletClientOptions } from '../model.js';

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

export async function validate(
  host: Extract<NestletClientOptions, { host: unknown }>['host'],
): Promise<void> {
  if (process.platform !== 'linux' || process.arch !== 'x64')
    throw new Error('Nestlet requires Linux x64');
  if (
    !host ||
    !host.backend ||
    !host.images ||
    Object.entries(host.images).length === 0 ||
    Object.keys(host.images).some((id) => !id || Buffer.byteLength(id) > 128)
  )
    throw new Error('Invalid Nestlet host configuration');
  validateAssets(host.assets);
  switch (host.backend.kind) {
    case 'qemu':
      try {
        await access('/dev/kvm', constants.R_OK | constants.W_OK);
      } catch {
        throw new Error('Nestlet requires accessible /dev/kvm (read and write)');
      }
      break;
    default:
      throw new Error('Invalid Nestlet host configuration');
  }
  const { assets, backend } = host;
  await Promise.all([
    check(host.executable, 'executable'),
    ...[assets.kernel, assets.initramfs, assets.bootImage, assets.blankDisk].map((path) =>
      check(path, 'file'),
    ),
    check(assets.cacheDir, 'writable-directory'),
    ...[backend.qemu, backend.qemuImg, assets.mkfsExt4]
      .filter((path): path is string => path !== undefined)
      .map((path) => check(path, 'executable')),
    ...Object.values(host.images).map((path) => check(path, 'directory')),
  ]);
}
