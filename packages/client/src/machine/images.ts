import { randomBytes } from 'node:crypto';
import { link, lstat, open, unlink } from 'node:fs/promises';
import type { FileHandle } from 'node:fs/promises';
import type { HostCapabilities } from '../model.js';
import type { BuildClient } from '../build-model.js';
import type { ImageClient, ImageOptions } from '../image-model.js';
import type { ImageTarget, MachinesApi } from '../rpc/connection.js';
import {
  InvalidReferenceError,
  MachineConfigError,
  MachineError,
  failedPrecondition,
  mapped,
  permissionDenied,
  resourceExhausted,
} from './errors.js';
import { buildOps } from './build.js';
import type { Transport } from './machine.js';

const chunkBytes = 1 << 20;

/** The registry a reference names: docker's rule, a first component with `.` or `:` or `localhost`. */
function registryOf(reference: string): string {
  const [first = '', ...rest] = reference.split('/');
  return rest.length > 0 && /[.:]|^localhost$/.test(first) ? first : 'docker.io';
}

function pullRequest(reference: unknown, platform: unknown): [string, string] {
  if (
    typeof reference !== 'string' ||
    reference === '' ||
    reference.length > 255 ||
    // eslint-disable-next-line no-control-regex
    /[\u0000-\u001f\u007f]/.test(reference)
  )
    throw new MachineConfigError(
      'reference',
      'must be 1-255 characters without control characters',
    );
  if (
    platform !== undefined &&
    (typeof platform !== 'string' || !/^linux\/[a-z0-9]+$/.test(platform))
  )
    throw new MachineConfigError('platform', 'must look like linux/<arch>');
  return [reference, platform ?? ''];
}

export const isImage = (value: unknown): value is { hostId: string; digest: string } =>
  typeof value === 'object' &&
  value !== null &&
  'kind' in value &&
  value.kind === 'image' &&
  'hostId' in value &&
  'digest' in value &&
  typeof value.hostId === 'string' &&
  typeof value.digest === 'string' &&
  value.hostId !== '' &&
  value.digest !== '';

/** The handle's host (empty for a string) and the reference to send, checked before any request. */
export function target(value: unknown): ImageTarget {
  if (typeof value === 'string' && value) return { hostId: '', reference: value };
  if (isImage(value)) return { hostId: value.hostId, reference: value.digest };
  throw new InvalidReferenceError('image', 'must be an Image or a tag or digest string');
}

function nonEmpty(field: string, value: unknown): string {
  if (typeof value !== 'string' || !value)
    throw new MachineConfigError(field, 'must be a non-empty string');
  return value;
}

async function regularFile(path: unknown): Promise<{ handle: FileHandle; size: bigint }> {
  const wire = nonEmpty('path', path);
  const handle = await open(wire, 'r').catch(() => {
    throw new MachineConfigError('path', 'must be an existing regular file');
  });
  try {
    const stat = await handle.stat({ bigint: true });
    if (!stat.isFile()) throw new MachineConfigError('path', 'must be an existing regular file');
    return { handle, size: stat.size };
  } catch (error) {
    await handle.close();
    throw error;
  }
}

/** Writes `chunks` to a private temporary file beside `path`, then links it into place. */
async function writeNew(path: string, chunks: AsyncIterable<Uint8Array>): Promise<void> {
  const partial = `${path}.partial-${randomBytes(8).toString('hex')}`;
  const handle = await open(partial, 'wx', 0o600);
  try {
    try {
      for await (const chunk of chunks) await handle.writeFile(chunk);
      await handle.sync();
    } finally {
      await handle.close();
    }
    // A link, unlike a rename, never replaces a file created since the caller's check.
    await link(partial, path).catch((error: unknown) => {
      if (error instanceof Error && 'code' in error && error.code === 'EEXIST')
        throw new MachineConfigError('path', 'already exists');
      throw error;
    });
  } finally {
    await unlink(partial).catch(() => undefined);
  }
}

/** Needs the images capability; `bound` also checks that a handle came from this host. */
export function imageBinding(negotiate: () => Promise<HostCapabilities>) {
  const gate = async (operation: string): Promise<HostCapabilities> => {
    const capabilities = await negotiate();
    if (!capabilities.images) throw new MachineError(operation, failedPrecondition);
    return capabilities;
  };
  const bound = async (operation: string, image: unknown) => {
    const ref = target(image);
    const { hostId } = await gate(operation);
    if (ref.hostId !== '' && ref.hostId !== hostId)
      throw new MachineConfigError('image', 'was issued by another host');
    return ref;
  };
  return { gate, bound };
}

/** Image catalog operations. A handle is plain data; the host owns the content it names. */
export function imageOps(
  transport: Transport,
  negotiate: () => Promise<HostCapabilities>,
): ImageClient & BuildClient {
  const { gate, bound } = imageBinding(negotiate);
  const run = async <T>(operation: string, send: (api: MachinesApi) => Promise<T>): Promise<T> => {
    await gate(operation);
    return mapped(operation, async () => send(await transport.machines()));
  };
  const on = async <T>(
    operation: string,
    image: unknown,
    send: (api: MachinesApi, ref: ImageTarget) => Promise<T>,
  ): Promise<T> => {
    const ref = await bound(operation, image);
    return mapped(operation, async () => send(await transport.machines(), ref));
  };
  const { signal } = transport;
  return {
    ...transfers(transport, gate, bound),
    ...buildOps(transport, negotiate),
    async pullImage(reference, options) {
      const [wire, platform] = pullRequest(reference, options?.platform);
      const { imagePull, registries } = await negotiate();
      // Refused here exactly as the host would, before a connection to it is needed.
      if (!imagePull) throw new MachineError('pullImage', failedPrecondition);
      if (!registries.includes(registryOf(wire)))
        throw new MachineError('pullImage', permissionDenied, { kind: 'registry-not-permitted' });
      const cancel = options?.signal ? AbortSignal.any([signal, options.signal]) : signal;
      return mapped('pullImage', async () =>
        (await transport.machines()).pullImage(wire, platform, cancel),
      );
    },
    listImages: async () => run('listImages', (api) => api.listImages(signal)),
    inspectImage: async (image) =>
      on('inspectImage', image, (api, ref) => api.inspectImage(ref, signal)),
    tagImage: async (image, tag) => {
      const wire = nonEmpty('tag', tag);
      return on('tagImage', image, (api, ref) => api.tagImage(ref, wire, signal));
    },
    removeImage: async (image) =>
      on('removeImage', image, (api, ref) => api.removeImage(ref, signal)),
    pruneImages: async () => run('pruneImages', (api) => api.pruneImages(signal)),
  };
}

type Gate = (operation: string) => Promise<HostCapabilities>;
type Bound = (operation: string, image: unknown) => Promise<ImageTarget>;

/** The two operations that move an archive between a file and the host. */
function transfers(
  transport: Transport,
  gate: Gate,
  bound: Bound,
): Pick<ImageClient, 'loadImage' | 'saveImage'> {
  const signalOf = ({ signal }: ImageOptions = {}) =>
    signal ? AbortSignal.any([transport.signal, signal]) : transport.signal;
  return {
    async loadImage(path, options) {
      const tag = options?.tag === undefined ? '' : nonEmpty('tag', options.tag);
      const { handle, size } = await regularFile(path);
      try {
        const { maxArchiveBytes } = await gate('loadImage');
        if (size > maxArchiveBytes) throw new MachineError('loadImage', resourceExhausted);
        const chunks = handle.createReadStream({ highWaterMark: chunkBytes, autoClose: false });
        return await mapped('loadImage', async () =>
          (await transport.machines()).loadImage(chunks, tag, signalOf(options)),
        );
      } finally {
        await handle.close();
      }
    },
    async saveImage(image, path, options) {
      const wire = nonEmpty('path', path);
      if (
        await lstat(wire).then(
          () => true,
          () => false,
        )
      )
        throw new MachineConfigError('path', 'already exists');
      const ref = await bound('saveImage', image);
      const signal = signalOf(options);
      await mapped('saveImage', async () =>
        writeNew(wire, (await transport.machines()).saveImage(ref, signal)),
      );
    },
  };
}
