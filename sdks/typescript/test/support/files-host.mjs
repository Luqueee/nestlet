import { create } from '@bufbuild/protobuf';
import { status } from '@grpc/grpc-js';
import { MachineState } from '../../dist/generated/machines_pb.js';
import { fakeHost, mib, statusOf, wire } from './machines-host.mjs';
import { definition } from './images-host.mjs';
import { methods } from './methods.mjs';

/** @import { ServerReadableStream, ServerWritableStream } from '@grpc/grpc-js' */
/** @import { MessageShape } from '@bufbuild/protobuf' */

const method = methods;
export const maxFileBytes = 5n * mib;
const hostDefault = 2 * 1024 * 1024;
const chunkBytes = 1 << 20;
const secret = 'secret host detail';

/** @typedef {{ holdRead?: Promise<void>, onChunk?: (count: number) => void, limit?: bigint }} Hooks */

/** @param {string} path @returns {{ code: number, message: string } | undefined} */
const refusal = (path) => {
  if (!path.startsWith('/'))
    return { code: status.INVALID_ARGUMENT, message: 'path', reason: 'invalid_argument' };
  if (path === '/outside')
    return { code: status.PERMISSION_DENIED, message: secret, reason: 'path_escape' };
  if (path === '/gone')
    return { code: status.NOT_FOUND, message: 'machine not found: x', reason: 'not_found' };
  if (path === '/stopped')
    return { code: status.FAILED_PRECONDITION, message: secret, reason: 'failed_precondition' };
  if (path === '/missing' || path.startsWith('/nodir/'))
    return { code: status.NOT_FOUND, message: 'file not found: secret', reason: 'file_not_found' };
  return undefined;
};

/** @typedef {{ machineId: string, path: string, mode: number, chunks: number, completed: boolean, cancelled: boolean }} Write */
/** @typedef {{ files: Map<string, { bytes: Buffer, mode: number }>, writes: Write[], reads: { machineId: string, path: string, maxBytes: bigint }[], hooks: Hooks, limit: bigint }} Store */

/** @param {Store} store */
const readFile =
  ({ files, reads, hooks, limit }) =>
  /** @param {ServerWritableStream<MessageShape<typeof method.readFile.input>, never>} call */
  async (call) => {
    const { machineId, path, maxBytes } = call.request;
    reads.push({ machineId, path, maxBytes });
    const refused = refusal(path);
    const entry = files.get(path);
    if (refused || !entry) {
      call.emit(
        'error',
        statusOf(
          refused ?? {
            code: status.NOT_FOUND,
            message: 'file not found: x',
            reason: 'file_not_found',
          },
        ),
      );
      return;
    }
    const bound = maxBytes === 0n ? hostDefault : Number(maxBytes);
    if (bound > Number(limit))
      call.emit(
        'error',
        statusOf({
          code: status.INVALID_ARGUMENT,
          message: 'max_bytes',
          reason: 'invalid_argument',
        }),
      );
    else if (entry.bytes.length > bound)
      call.emit(
        'error',
        statusOf({ code: status.RESOURCE_EXHAUSTED, message: secret, reason: 'file_too_large' }),
      );
    else {
      for (let at = 0; at < entry.bytes.length; at += chunkBytes) {
        call.write(
          create(method.readFile.output, { data: entry.bytes.subarray(at, at + chunkBytes) }),
        );
        await hooks.holdRead;
      }
      call.end();
    }
  };

/** @param {Store} store @param {Write} record @param {Buffer[]} data */
function finish({ files, limit }, record, data) {
  const refused = refusal(record.path);
  const bytes = Buffer.concat(data);
  if (refused) return { error: statusOf(refused) };
  if (bytes.length > Number(limit))
    return {
      error: statusOf({
        code: status.RESOURCE_EXHAUSTED,
        message: secret,
        reason: 'file_too_large',
      }),
    };
  files.set(record.path, { bytes, mode: record.mode || 0o644 });
  record.completed = true;
  return { reply: create(method.writeFile.output, { sizeBytes: BigInt(bytes.length) }) };
}

/** @param {Store} store */
const writeFile =
  (store) =>
  /**
   * @param {ServerReadableStream<MessageShape<typeof method.writeFile.input>, never>} call
   * @param {(error: object | null, reply?: MessageShape<typeof method.writeFile.output>) => void} callback
   */
  (call, callback) => {
    /** @type {Write} */
    const record = {
      machineId: '',
      path: '',
      mode: 0,
      chunks: 0,
      completed: false,
      cancelled: false,
    };
    store.writes.push(record);
    /** @type {Buffer[]} */
    const data = [];
    call.on('cancelled', () => (record.cancelled = true));
    call.on('data', (/** @type {MessageShape<typeof method.writeFile.input>} */ message) => {
      if (message.part.case === 'header') Object.assign(record, message.part.value);
      else if (message.part.case === 'data') {
        record.chunks += 1;
        data.push(Buffer.from(message.part.value));
        store.hooks.onChunk?.(record.chunks);
      }
    });
    // A cancelled call ends its request stream too; the cancellation arrives a moment later.
    call.on('end', () =>
      setTimeout(() => {
        if (record.cancelled || call.cancelled) return;
        const { error, reply } = finish(store, record, data);
        callback(error ?? null, reply);
      }, 20),
    );
  };

/**
 * An in-memory file store with the host's codes, as extra methods for `fakeHost`. Special paths:
 * `/missing` is a missing file, `/outside` leaves the root, `/gone` is an unknown machine and
 * `/stopped` a machine that is not running; `/nodir/x` has no parent directory.
 * `hooks.holdRead` keeps a read open after each chunk, `hooks.onChunk(count)` runs as each write
 * chunk arrives and `hooks.limit` replaces the file bound.
 * @param {Hooks} [hooks]
 */
export function fileStore(hooks = {}) {
  /** @type {Store} */
  const store = {
    files: new Map(),
    writes: [],
    reads: [],
    hooks,
    limit: hooks.limit ?? maxFileBytes,
  };
  return {
    files: store.files,
    writes: store.writes,
    reads: store.reads,
    extra: {
      definitions: {
        ReadFile: definition(method.readFile, false, true),
        WriteFile: definition(method.writeFile, true, false),
      },
      implementations: { ReadFile: readFile(store), WriteFile: writeFile(store) },
    },
  };
}

/**
 * A fake host with one running machine `m-1` and the file store.
 * @param {Hooks} [hooks]
 * @param {Partial<import('./machines-host.mjs').Handlers>} [handlers]
 */
export async function fileHost(hooks, handlers = {}) {
  const store = fileStore(hooks);
  const host = await fakeHost(
    {
      negotiate: () => ({
        systemDisks: true,
        files: true,
        maxFileBytes: hooks?.limit ?? maxFileBytes,
      }),
      start: (r) => wire('m-1', MachineState.RUNNING, r.name),
      ...handlers,
    },
    store.extra,
  );
  const machine = await host.client.machines.builder().system('base').start();
  return { ...host, ...store, machine };
}
