import { constants } from 'node:fs';
import { open } from 'node:fs/promises';
import type { FileHandle } from 'node:fs/promises';
import type { FileReadOptions, FileWriteOptions, MachineFiles } from '../file-model.js';
import type { HostCapabilities } from '../model.js';
import {
  MachineConfigError,
  MachineError,
  failedPrecondition,
  mapped,
  resourceExhausted,
} from './errors.js';
import type { Transport } from './machine.js';

const chunkBytes = 1 << 20;
const maxMode = 0o7777;

function absolute(field: string, value: unknown): string {
  if (typeof value !== 'string' || !value.startsWith('/') || value.includes('\0'))
    throw new MachineConfigError(field, 'must be an absolute path without NUL');
  return value;
}

function permissions(options: FileWriteOptions = {}): number {
  const { mode = 0 } = options;
  if (!Number.isInteger(mode) || mode < 0 || mode > maxMode)
    throw new MachineConfigError('mode', 'must be an integer from 0 to 0o7777');
  return mode;
}

function readBound(options: FileReadOptions = {}): number | undefined {
  const { maxBytes } = options;
  if (maxBytes !== undefined && (!Number.isSafeInteger(maxBytes) || maxBytes < 1))
    throw new MachineConfigError('maxBytes', 'must be a positive integer');
  return maxBytes;
}

function bytesOf(data: unknown): Uint8Array {
  if (typeof data === 'string') return Buffer.from(data, 'utf8');
  if (data instanceof Uint8Array) return data;
  throw new MachineConfigError('data', 'must be a Uint8Array or a string');
}

const tooLarge = () => new MachineError('writeFile', resourceExhausted, { kind: 'file-too-large' });

/** The local file as it was opened: never a link, and regular. */
async function localFile(path: unknown): Promise<{ handle: FileHandle; size: number }> {
  if (typeof path !== 'string' || !path || path.includes('\0'))
    throw new MachineConfigError('localPath', 'must be a non-empty path without NUL');
  // O_NONBLOCK keeps a FIFO from blocking the open; the stat below refuses it.
  const flags = constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK;
  const handle = await open(path, flags).catch(() => {
    throw new MachineConfigError('localPath', 'must be an existing regular file, not a link');
  });
  try {
    const stat = await handle.stat();
    if (!stat.isFile())
      throw new MachineConfigError('localPath', 'must be an existing regular file, not a link');
    return { handle, size: stat.size };
  } catch (error) {
    await handle.close();
    throw error;
  }
}

const changed = () => new MachineConfigError('localPath', 'changed size while uploading');

/** Sends exactly `size` bytes; a file that changed meanwhile aborts the call before it completes. */
async function* fileChunks(handle: FileHandle, size: number): AsyncGenerator<Uint8Array> {
  let sent = 0;
  for (;;) {
    // A fresh buffer per chunk: the transport may still hold the previous one. One byte more
    // than the file fits, so growth shows as an excess read.
    const buffer = Buffer.allocUnsafe(Math.min(chunkBytes, size - sent + 1));
    const { bytesRead } = await handle.read(buffer, 0, buffer.length, null);
    if (bytesRead === 0) break;
    sent += bytesRead;
    if (sent > size) throw changed();
    yield buffer.subarray(0, bytesRead);
  }
  if (sent !== size) throw changed();
}

async function* slices(data: Uint8Array): AsyncGenerator<Uint8Array> {
  for (let at = 0; at < data.length; at += chunkBytes) yield data.subarray(at, at + chunkBytes);
}

/** `Machine.files` of machine `id`. */
export function machineFiles(
  { machines, signal }: Transport,
  id: string,
  negotiate: () => Promise<HostCapabilities>,
): MachineFiles {
  const gate = async (operation: string) => {
    const capabilities = await negotiate();
    if (!capabilities.files) throw new MachineError(operation, failedPrecondition);
    return capabilities.maxFileBytes;
  };
  const send = async (path: string, wireMode: number, chunks: AsyncIterable<Uint8Array>) => {
    const sizeBytes = await mapped('writeFile', async () =>
      (await machines()).writeFile({ machineId: id, path, mode: wireMode }, chunks, signal),
    );
    return { sizeBytes };
  };
  return {
    async read(path, options) {
      const wire = absolute('path', path);
      const maxBytes = readBound(options);
      const limit = await gate('readFile');
      if (maxBytes !== undefined && maxBytes > limit)
        throw new MachineConfigError('maxBytes', 'must not exceed the host maxFileBytes');
      return mapped('readFile', async () =>
        (await machines()).readFile(id, wire, maxBytes ?? 0, signal),
      );
    },
    async write(path, data, options) {
      const wire = absolute('path', path);
      const wireMode = permissions(options);
      const bytes = bytesOf(data);
      const limit = await gate('writeFile');
      if (bytes.length > limit) throw tooLarge();
      return send(wire, wireMode, slices(bytes));
    },
    async upload(localPath, remotePath, options) {
      const wire = absolute('remotePath', remotePath);
      const wireMode = permissions(options);
      const { handle, size } = await localFile(localPath);
      try {
        if (size > (await gate('writeFile'))) throw tooLarge();
        return await send(wire, wireMode, fileChunks(handle, size));
      } finally {
        await handle.close();
      }
    },
  };
}
