import { constants } from 'node:fs';
import type { FileHandle } from 'node:fs/promises';
import { lstat, open } from 'node:fs/promises';
import type { HostCapabilities } from '../facade/capabilities';
import type { FileWriteResult } from '../facade/files';
import { toFileWriteResult } from '../facade/files_wire';
import type { FileReadOptions, FileWriteOptions } from './options';
import { MachinesService } from '../generated/machines_pb';
import { MachineConfigError, MachineError, mapped, resourceExhausted } from './errors';
import { framed } from './transfer';
import type { Transport } from './transport';

type Gate = (operation: string, capability: keyof HostCapabilities) => Promise<HostCapabilities>;

const chunkBytes = 1 << 20;
const fileDeadline = 600_000;

async function joined(chunks: AsyncIterable<{ readonly data: Uint8Array }>): Promise<Uint8Array> {
  const parts: Uint8Array[] = [];
  let size = 0;
  for await (const { data } of chunks) {
    parts.push(data);
    size += data.length;
  }
  const bytes = new Uint8Array(size);
  let at = 0;
  for (const part of parts) {
    bytes.set(part, at);
    at += part.length;
  }
  return bytes;
}

function bytesOf(data: unknown): Uint8Array {
  if (typeof data === 'string') return Buffer.from(data, 'utf8');
  if (data instanceof Uint8Array) return data;
  throw new MachineConfigError('data', 'must be a Uint8Array or a string');
}

async function* slices(data: Uint8Array): AsyncGenerator<Uint8Array> {
  for (let at = 0; at < data.length; at += chunkBytes) yield data.subarray(at, at + chunkBytes);
}

const notRegular = () =>
  new MachineConfigError('localPath', 'must be an existing regular file, not a link');

/** The local file as it was opened: never a link, and regular. */
async function localFile(path: unknown): Promise<{ handle: FileHandle; size: number }> {
  if (typeof path !== 'string' || !path || path.includes('\0'))
    throw new MachineConfigError('localPath', 'must be a non-empty path without NUL');
  // Windows has no O_NOFOLLOW, so a link has to be looked for before the open.
  if (process.platform === 'win32' && (await lstat(path).catch(() => undefined))?.isSymbolicLink())
    throw notRegular();
  // O_NONBLOCK keeps a FIFO from blocking the open; the stat below refuses it.
  const flags = constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK;
  const handle = await open(path, flags).catch(() => {
    throw notRegular();
  });
  try {
    const stat = await handle.stat();
    if (!stat.isFile()) throw notRegular();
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

interface Context {
  readonly t: Transport;
  readonly id: string;
}

const tooLarge = () => new MachineError('writeFile', resourceExhausted, { kind: 'file-too-large' });

const send = (
  { t, id }: Context,
  path: string,
  options: FileWriteOptions,
  chunks: AsyncIterable<Uint8Array>,
) =>
  mapped('writeFile', async () =>
    toFileWriteResult(
      await (
        await t.machines()
      ).upload(
        MachinesService.method.uploadMachineFile,
        framed({ machineId: id, path, mode: options.mode ?? 0 }, chunks),
        t.signal,
        fileDeadline,
      ),
    ),
  );

async function read({ t, id }: Context, path: string, options: FileReadOptions) {
  const request = { machineId: id, path, maxBytes: BigInt(options.maxBytes ?? 0) };
  return mapped('readFile', async () =>
    joined(
      (await t.machines()).download(
        MachinesService.method.downloadMachineFile,
        request,
        t.signal,
        fileDeadline,
      ),
    ),
  );
}

/** Reading, writing and uploading files of one machine. */
export function machineFiles(t: Transport, id: string, gate: Gate) {
  const cx = { t, id };
  return {
    /** Reads the whole file into memory. */
    async read(path: string, options: FileReadOptions = {}): Promise<Uint8Array> {
      await gate('readFile', 'files');
      return read(cx, path, options);
    },
    /** Creates the file or atomically replaces it; the parent directory must exist. A string is UTF-8. A link at the final component is refused. */
    async write(
      path: string,
      data: Uint8Array | string,
      options: FileWriteOptions = {},
    ): Promise<FileWriteResult> {
      const bytes = bytesOf(data);
      const capabilities = await gate('writeFile', 'files');
      if (bytes.length > capabilities.maxFileBytes) throw tooLarge();
      return send(cx, path, options, slices(bytes));
    },
    /** Streams the local regular file `localPath` (never a link, directory or pipe) to `remotePath` like `write`. A file that changes size while it is sent aborts the upload and leaves nothing. The only operation that reads a caller-selected local path. */
    async upload(
      localPath: string,
      remotePath: string,
      options: FileWriteOptions = {},
    ): Promise<FileWriteResult> {
      const { handle, size } = await localFile(localPath);
      try {
        if (size > (await gate('writeFile', 'files')).maxFileBytes) throw tooLarge();
        return await send(cx, remotePath, options, fileChunks(handle, size));
      } finally {
        await handle.close();
      }
    },
  };
}
