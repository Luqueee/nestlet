// L2: reading a local directory is the one part of a build the host cannot do. This file lists
// the files and streams them as they are; the host applies the ignore patterns and the path rules.
import { constants } from 'node:fs';
import { lstat, open, readFile, readdir, readlink, stat } from 'node:fs/promises';
import { join } from 'node:path';
import { BuildEntryKind } from '../../generated/build_pb';
import type { machineOperations } from '../../facade/machines_ops';
import { MachineConfigError } from '../errors';

export type UploadBuild = ReturnType<typeof machineOperations>['uploadBuild'];
/** The context entries and file data the build upload takes after its header. */
export type Part = Parameters<UploadBuild>[1] extends AsyncIterable<infer P> ? P : never;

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

/** The lines of the context's own `.dockerignore`, then the caller's patterns; the host reads them. */
export async function ignorePatterns(
  directory: string,
  patterns: readonly string[] = [],
): Promise<string[]> {
  const file = join(directory, '.dockerignore');
  const regular = (await lstat(file).catch(() => undefined))?.isFile() ?? false;
  const text = regular ? await readFile(file, 'utf8') : '';
  return [...text.split(/\r?\n/), ...patterns];
}

const bytewise = (a: string, b: string) => Buffer.compare(Buffer.from(a), Buffer.from(b));

async function* sendFile(name: string, full: string, signal: AbortSignal): AsyncGenerator<Part> {
  const flags = constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK;
  const handle = await open(full, flags).catch(() => {
    throw new MachineConfigError('context', `cannot read ${name}`);
  });
  try {
    const info = await handle.stat();
    // Raced into something else since the listing; sockets and the like are skipped anyway.
    if (!info.isFile()) return;
    yield {
      case: 'entry',
      value: {
        path: name,
        kind: BuildEntryKind.FILE,
        mode: info.mode & 0o7777,
        size: BigInt(info.size),
      },
    };
    let sent = 0;
    for (;;) {
      signal.throwIfAborted();
      // One byte more than the file holds, so growth shows as an excess read.
      const buffer = Buffer.allocUnsafe(Math.min(chunkBytes, info.size - sent + 1));
      const { bytesRead } = await handle.read(buffer, 0, buffer.length, null);
      if (bytesRead === 0) break;
      sent += bytesRead;
      if (sent > info.size) break;
      yield { case: 'data', value: buffer.subarray(0, bytesRead) };
    }
    if (sent !== info.size)
      throw new MachineConfigError('context', `${name} changed while it was sent`);
  } finally {
    await handle.close();
  }
}

/**
 * Every directory, file and link below `root`, in byte order with a directory before what it
 * holds, as the entries and file data of a build upload. Links are never followed; sockets, pipes
 * and devices are skipped.
 */
export async function* contextParts(
  root: string,
  signal: AbortSignal,
  base = '',
): AsyncGenerator<Part> {
  const names = (await readdir(join(root, base))).toSorted(bytewise);
  for (const name of names) {
    signal.throwIfAborted();
    const path = base === '' ? name : `${base}/${name}`;
    const full = join(root, path);
    const info = await lstat(full);
    if (info.isDirectory()) {
      yield {
        case: 'entry',
        value: { path, kind: BuildEntryKind.DIRECTORY, mode: info.mode & 0o7777 },
      };
      yield* contextParts(root, signal, path);
    } else if (info.isSymbolicLink()) {
      yield {
        case: 'entry',
        value: {
          path,
          kind: BuildEntryKind.SYMLINK,
          mode: 0o777,
          linkTarget: await readlink(full),
        },
      };
    } else if (info.isFile()) yield* sendFile(path, full, signal);
  }
}
