import { constants } from 'node:fs';
import { lstat, mkdtemp, open, readFile, readdir, readlink, rm, stat } from 'node:fs/promises';
import type { FileHandle } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { Readable } from 'node:stream';
import { MachineConfigError, MachineError, resourceExhausted } from './errors.js';
import { ignorer, type Ignore } from './ignore.js';
import { block, end, header, padding, type Entry } from './tar.js';

const chunkBytes = 1 << 20;

/** A directory the caller named as the build context. */
export async function contextDirectory(path: unknown): Promise<string> {
  if (typeof path !== 'string' || !path || path.includes('\0'))
    throw new MachineConfigError('context', 'must be a non-empty directory path');
  const info = await stat(path).catch(() => undefined);
  if (!info?.isDirectory())
    throw new MachineConfigError('context', 'must be an existing directory');
  return path;
}

/** The patterns of the context's own `.dockerignore`, then the caller's. */
export async function ignoreRules(
  directory: string,
  patterns: readonly string[] = [],
): Promise<Ignore> {
  const file = join(directory, '.dockerignore');
  const regular = (await lstat(file).catch(() => undefined))?.isFile() ?? false;
  const text = regular ? await readFile(file, 'utf8') : '';
  return ignorer([...text.split(/\r?\n/), ...patterns]);
}

/** A `copy` source must exist in the context, not behind a link, and not be excluded. */
export async function checkCopy(directory: string, ignore: Ignore, source: string): Promise<void> {
  const parts = source.split('/').filter((part) => part !== '' && part !== '.');
  let path = '';
  for (const [index, part] of parts.entries()) {
    path = path === '' ? part : `${path}/${part}`;
    const info = await lstat(join(directory, path)).catch(() => undefined);
    const reason = !info
      ? 'does not exist in the build context'
      : index < parts.length - 1 && !info.isDirectory()
        ? 'must not pass through a link or a file'
        : ignore(path, info.isDirectory())
          ? 'is excluded by an ignore pattern'
          : undefined;
    if (reason !== undefined) throw new MachineConfigError('copy', `${source} ${reason}`);
  }
}

interface Out {
  readonly handle: FileHandle;
  readonly limit: number;
  readonly signal: AbortSignal;
  size: number;
}

/** Counts `bytes` against the limit before they are written or read. */
function reserve(out: Out, bytes: number): void {
  out.size += bytes;
  if (out.size > out.limit) throw new MachineError('buildImage', resourceExhausted);
}

async function add(out: Out, data: Buffer): Promise<void> {
  await out.handle.write(data);
}

async function addFile(out: Out, name: string, full: string): Promise<void> {
  const flags = constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK;
  const file = await open(full, flags).catch(() => {
    throw new MachineConfigError('context', `cannot read ${name}`);
  });
  try {
    const info = await file.stat();
    // Raced into something else since the listing; sockets and the like are skipped anyway.
    if (!info.isFile()) return;
    reserve(out, block + info.size + padding(info.size));
    await add(out, header({ name, type: 'file', mode: info.mode & 0o7777, size: info.size }));
    let sent = 0;
    for (;;) {
      out.signal.throwIfAborted();
      // One byte more than the file fits, so growth shows as an excess read.
      const buffer = Buffer.allocUnsafe(Math.min(chunkBytes, info.size - sent + 1));
      const { bytesRead } = await file.read(buffer, 0, buffer.length, null);
      if (bytesRead === 0) break;
      sent += bytesRead;
      if (sent > info.size) break;
      await add(out, buffer.subarray(0, bytesRead));
    }
    if (sent !== info.size)
      throw new MachineConfigError('context', `${name} changed while packing`);
    await add(out, Buffer.alloc(padding(info.size)));
  } finally {
    await file.close();
  }
}

async function entry(out: Out, e: Entry): Promise<void> {
  reserve(out, block);
  await add(out, header(e));
}

const bytewise = (a: string, b: string) => Buffer.compare(Buffer.from(a), Buffer.from(b));

async function walk(out: Out, root: string, ignore: Ignore, base: string): Promise<void> {
  const names = (await readdir(join(root, base))).toSorted(bytewise);
  for (const name of names) {
    out.signal.throwIfAborted();
    const path = base === '' ? name : `${base}/${name}`;
    const full = join(root, path);
    const info = await lstat(full);
    if (ignore(path, info.isDirectory())) continue;
    if (info.isDirectory()) {
      await entry(out, { name: path, type: 'directory', mode: info.mode & 0o7777, size: 0 });
      await walk(out, root, ignore, path);
    } else if (info.isSymbolicLink()) {
      const link = await readlink(full);
      await entry(out, { name: path, type: 'symlink', mode: 0o777, size: 0, link });
    } else if (info.isFile()) await addFile(out, path, full);
  }
}

async function* chunksOf(file: string): AsyncGenerator<Uint8Array> {
  const handle = await open(file, 'r');
  try {
    for (;;) {
      const buffer = Buffer.allocUnsafe(chunkBytes);
      const { bytesRead } = await handle.read(buffer, 0, chunkBytes, null);
      if (bytesRead === 0) return;
      yield buffer.subarray(0, bytesRead);
    }
  } finally {
    await handle.close();
  }
}

/**
 * Packs `directory` into one ustar archive in a private temporary file (deleted when `use` ends)
 * and hands `use` its chunks of at most 1 MiB. Packing stops as soon as the archive would pass
 * `limit`. Without a directory the archive is empty.
 */
export async function withContext<T>(
  source: { readonly directory: string; readonly ignore: Ignore } | undefined,
  limit: number,
  signal: AbortSignal,
  use: (chunks: AsyncIterable<Uint8Array>) => Promise<T>,
): Promise<T> {
  if (source === undefined) return use(Readable.from([end]));
  const scratch = await mkdtemp(join(tmpdir(), 'nestlet-build-'));
  try {
    const file = join(scratch, 'context.tar');
    const handle = await open(file, 'wx', 0o600);
    try {
      const out: Out = { handle, limit, signal, size: 0 };
      await walk(out, source.directory, source.ignore, '');
      reserve(out, end.length);
      await add(out, end);
    } finally {
      await handle.close();
    }
    return await use(chunksOf(file));
  } finally {
    await rm(scratch, { recursive: true, force: true });
  }
}
