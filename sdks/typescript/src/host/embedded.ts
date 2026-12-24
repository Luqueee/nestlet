import { createHash } from 'node:crypto';
import { constants } from 'node:fs';
import { open, readFile } from 'node:fs/promises';
import Module, { createRequire } from 'node:module';
import { dirname, join, resolve } from 'node:path';
import { MachinesService } from '../generated/machines_pb';
import type { EmbeddedOptions } from '../model/core';
import type { HostConnection } from '../rpc/connection';
import { embeddedMachines, importDisk, type NativeRuntime } from '../rpc/embedded';
import { HostSetupError } from './errors';

type Pin = { version: string; manifestSha256: string; addonSha256: string };
type Addon = {
  open(options: {
    path: string;
    version: string;
    manifestSha256: Buffer;
    engineLimit: bigint;
    dataDir?: string;
    imageCacheLimit?: bigint;
  }): Promise<NativeRuntime>;
};

const digest = /^[0-9a-f]{64}$/;
const require = createRequire(import.meta.url);

function record(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null;
}

function isAddon(value: unknown): value is Addon {
  return record(value) && typeof value.open === 'function';
}

async function addon(path: string, expected: string): Promise<Addon> {
  const file = await open(path, constants.O_RDONLY | constants.O_NOFOLLOW);
  try {
    if (!(await file.stat()).isFile()) throw new Error('Native addon is not a regular file');
    const hash = createHash('sha256');
    for await (const chunk of file.createReadStream({ autoClose: false })) {
      if (!Buffer.isBuffer(chunk)) throw new Error('Invalid native addon data');
      hash.update(chunk);
    }
    if (hash.digest('hex') !== expected) throw new Error('Native addon integrity check failed');
    const native = new Module(path);
    process.dlopen(native, `/proc/self/fd/${file.fd}`);
    const result: unknown = native.exports;
    if (!isAddon(result)) throw new Error('Native addon has an incompatible ABI');
    return result;
  } finally {
    await file.close();
  }
}

/** A private in-process runtime; installed package files are never downloaded at first use. */
export async function embedded(
  signal: AbortSignal,
  options: EmbeddedOptions = {},
): Promise<HostConnection> {
  try {
    return await openEmbedded(signal, options);
  } catch (error) {
    if (signal.aborted && !(error instanceof AggregateError)) throw signal.reason;
    throw new HostSetupError(
      `Cannot start embedded Nestlet: ${error instanceof Error ? error.message : String(error)}`,
      { cause: error },
    );
  }
}

async function artifactPin(): Promise<Pin> {
  const sdk: unknown = JSON.parse(
    await readFile(new URL('../../package.json', import.meta.url), 'utf8'),
  );
  const pin = record(sdk) ? sdk.nestletEmbedded : undefined;
  if (
    !record(pin) ||
    typeof pin.version !== 'string' ||
    typeof pin.manifestSha256 !== 'string' ||
    !digest.test(pin.manifestSha256) ||
    typeof pin.addonSha256 !== 'string' ||
    !digest.test(pin.addonSha256)
  )
    throw new Error('Embedded Nestlet artifacts are not pinned; reinstall a complete SDK package');
  return {
    version: pin.version,
    manifestSha256: pin.manifestSha256,
    addonSha256: pin.addonSha256,
  };
}

function enginePath(): string {
  try {
    return dirname(require.resolve('@nestlet/engine-linux-x64/package.json'));
  } catch (error) {
    throw new Error('Embedded Nestlet engine is missing; reinstall the matching SDK package', {
      cause: error,
    });
  }
}

async function importSource(
  runtime: NativeRuntime,
  source: { path: string; id: string; role: string },
  signal: AbortSignal,
) {
  signal.throwIfAborted();
  const file = await open(source.path, constants.O_RDONLY | constants.O_NONBLOCK);
  try {
    return await importDisk(runtime, { fd: file.fd, id: source.id, role: source.role }, signal);
  } finally {
    await file.close();
  }
}

/** The options as the addon takes them; it has the defaults. */
export function storageOptions({ dataDir, imageCacheLimitMiB }: EmbeddedOptions) {
  if (dataDir !== undefined && (dataDir === '' || dataDir.includes('\0')))
    throw new Error('`dataDir` must be the path of a directory');
  if (
    imageCacheLimitMiB !== undefined &&
    (!Number.isSafeInteger(imageCacheLimitMiB) || imageCacheLimitMiB < 1)
  )
    throw new Error('`imageCacheLimitMiB` must be a positive integer');
  return {
    ...(dataDir !== undefined && { dataDir: resolve(dataDir) }),
    ...(imageCacheLimitMiB !== undefined && {
      imageCacheLimit: BigInt(imageCacheLimitMiB) * 1024n ** 2n,
    }),
  };
}

async function openEmbedded(
  signal: AbortSignal,
  options: EmbeddedOptions,
): Promise<HostConnection> {
  signal.throwIfAborted();
  const storage = storageOptions(options);
  if (process.platform !== 'linux' || process.arch !== 'x64')
    throw new Error(
      'Embedded Nestlet requires Linux x86-64; on macOS and Windows install Nestlet, run `nestlet daemon install` and pass the socket or pipe it prints as `socketPath` or NESTLET_SOCKET',
    );
  const pin = await artifactPin();
  const engine = enginePath();
  const native = await addon(join(engine, 'lib', 'nestlet.node'), pin.addonSha256);
  signal.throwIfAborted();
  const runtime = await native.open({
    path: engine,
    version: pin.version,
    manifestSha256: Buffer.from(pin.manifestSha256, 'hex'),
    engineLimit: 2n * 1024n ** 3n,
    ...storage,
  });
  if (signal.aborted) {
    try {
      await runtime.close();
    } catch (error) {
      throw new AggregateError(
        [signal.reason, error],
        'Runtime initialization was cancelled and cleanup failed',
        { cause: error },
      );
    }
    throw signal.reason;
  }
  const machines = embeddedMachines(runtime);
  return {
    machines,
    importDisk: (source, importSignal) => importSource(runtime, source, importSignal),
    probe: (probeSignal) =>
      machines.call(
        MachinesService.method.getMachine,
        { machineId: '00000000-0000-4000-8000-000000000000' },
        probeSignal,
        250,
      ),
    close: () => runtime.close(),
  };
}
