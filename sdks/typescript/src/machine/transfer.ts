import { randomBytes } from 'node:crypto';
import type { FileHandle } from 'node:fs/promises';
import { link, open, unlink } from 'node:fs/promises';
import { MachineConfigError } from './errors';
import { nonEmpty } from './references';

/** An existing regular file, opened for reading, with its size. */
export async function regularFile(path: unknown): Promise<{ handle: FileHandle; size: bigint }> {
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

/** A request stream: the header part, then the data in parts. */
export async function* framed<T>(header: T, chunks: AsyncIterable<Uint8Array>) {
  yield { part: { case: 'header' as const, value: header } };
  for await (const data of chunks) yield { part: { case: 'data' as const, value: data } };
}

/** The data parts of a download of an image archive; any other part is a protocol error. */
export async function* archiveData(
  chunks: AsyncIterable<{
    readonly part: { readonly case: string | undefined; readonly value?: unknown };
  }>,
): AsyncGenerator<Uint8Array> {
  for await (const chunk of chunks) {
    const { case: kind, value } = chunk.part;
    if (kind !== 'data' || !(value instanceof Uint8Array))
      throw new Error('Invalid Nestlet image archive');
    yield value;
  }
}

/** Writes `chunks` to a private temporary file beside `path`, then links it into place. */
export async function writeNew(path: string, chunks: AsyncIterable<Uint8Array>): Promise<void> {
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
