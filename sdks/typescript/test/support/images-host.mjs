import { create, fromBinary, toBinary } from '@bufbuild/protobuf';
import { status } from '@grpc/grpc-js';
import { MachineState } from '../../dist/generated/machines_pb.js';
import { Fail, fakeHost, statusOf, stored, wire } from './machines-host.mjs';
import {
  Catalog,
  chunkBytes,
  configJson,
  hostId,
  layer,
  magic,
  maxArchiveBytes,
} from './images-catalog.mjs';
import { methods, typeName } from './methods.mjs';

export { archive, hostId, magic, maxArchiveBytes } from './images-catalog.mjs';

/** @import { DescMessage, MessageShape } from '@bufbuild/protobuf' */
/** @import { ServerReadableStream, ServerWritableStream } from '@grpc/grpc-js' */
/** @import { Ref } from './images-catalog.mjs' */

const method = methods;
/** @typedef {MessageShape<typeof method.loadImage.input>} Chunk */
/** @typedef {{ loads: { tag?: string, parts: string[], chunks: Buffer[] }[], state: { cancelled: number, savedChunks: number } }} Record */
/** @typedef {{ onLoadChunk?: (count: number) => void, saveFault?: number, holdSave?: Promise<void>, pageSize?: number, stuckToken?: boolean }} Hooks */

/**
 * @param {{ name: string, input: DescMessage, output: DescMessage }} m
 * @param {boolean} requestStream @param {boolean} responseStream
 */
export const definition = (m, requestStream, responseStream) => ({
  path: `/${typeName}/${m.name}`,
  requestStream,
  responseStream,
  requestSerialize: (/** @type {never} */ v) => Buffer.from(toBinary(m.input, v)),
  requestDeserialize: (/** @type {Buffer} */ b) => fromBinary(m.input, b),
  responseSerialize: (/** @type {never} */ v) => Buffer.from(toBinary(m.output, v)),
  responseDeserialize: (/** @type {Buffer} */ b) => fromBinary(m.output, b),
});

export const failure = statusOf;
const unverified = new Fail(
  status.INVALID_ARGUMENT,
  'image verification failed: secret',
  'image_verification_failed',
);

/**
 * A unary handler as the service implementation, mapping `Fail` to a status.
 * @template {{ input: DescMessage, output: DescMessage }} M
 * @param {M} m
 * @param {(request: MessageShape<M['input']>) => import('@bufbuild/protobuf').MessageInitShape<M['output']>} handler
 */
const unary =
  (m, handler) =>
  /** @param {{ request: MessageShape<M['input']> }} call @param {(error: object | null, reply?: MessageShape<M['output']>) => void} callback */
  (call, callback) => {
    try {
      callback(null, create(m.output, handler(call.request)));
    } catch (error) {
      if (!(error instanceof Fail)) throw error;
      callback(failure(error));
    }
  };

/**
 * @param {Catalog} catalog @param {Hooks} hooks
 * @param {Record} record
 */
function loadImage(catalog, hooks, record) {
  return (
    /** @type {ServerReadableStream<Chunk, never>} */ call,
    /** @type {(error: object | null, reply?: MessageShape<typeof method.loadImage.output>) => void} */ callback,
  ) => {
    /** @type {(typeof record.loads)[number]} */
    const load = { parts: [], chunks: [] };
    record.loads.push(load);
    let size = 0n;
    let failed = false;
    call.on('cancelled', () => (record.state.cancelled += 1));
    call.on('data', (/** @type {Chunk} */ message) => {
      if (failed) return;
      load.parts.push(message.part.case ?? 'none');
      if (message.part.case === 'header') load.tag = message.part.value.tag;
      if (message.part.case !== 'data') return;
      load.chunks.push(Buffer.from(message.part.value));
      size += BigInt(message.part.value.length);
      hooks.onLoadChunk?.(load.chunks.length);
      if (size > maxArchiveBytes) {
        failed = true;
        callback(failure(new Fail(status.RESOURCE_EXHAUSTED)));
      }
    });
    call.on('end', () => {
      if (failed) return;
      const bytes = Buffer.concat(load.chunks);
      if (!bytes.subarray(0, magic.length).equals(Buffer.from(magic)))
        return callback(failure(unverified));
      try {
        const digest = catalog.seed(bytes, load.tag);
        callback(null, create(method.loadImage.output, catalog.wire(digest)));
      } catch (error) {
        if (!(error instanceof Fail)) throw error;
        callback(failure(error));
      }
    });
  };
}

/** @param {Catalog} catalog @param {Hooks} hooks @param {Record} record */
function saveImage(catalog, hooks, record) {
  return async (/** @type {ServerWritableStream<Ref, never>} */ call) => {
    try {
      const bytes = catalog.images.get(catalog.resolve(call.request))?.bytes ?? Buffer.alloc(0);
      for (let at = 0; at < bytes.length; at += chunkBytes) {
        const value = bytes.subarray(at, at + chunkBytes);
        call.write(create(method.saveImage.output, { part: { case: 'data', value } }));
        record.state.savedChunks += 1;
        if (hooks.saveFault !== undefined) {
          call.emit('error', { code: hooks.saveFault, details: 'secret host detail' });
          return;
        }
        await hooks.holdSave;
      }
      call.end();
    } catch (error) {
      if (!(error instanceof Fail)) throw error;
      call.emit('error', statusOf(error));
    }
  };
}

/** @param {Catalog} catalog @param {Hooks} hooks */
function unaryHandlers(catalog, hooks) {
  return {
    ListImages: unary(method.listImages, (r) =>
      catalog.page(r.pageToken, hooks.pageSize ?? 2, hooks.stuckToken),
    ),
    InspectImage: unary(method.inspectImage, (ref) => ({
      image: catalog.wire(catalog.resolve(ref)),
      layers: [layer],
      configJson,
    })),
    TagImage: unary(method.tagImage, (request) => {
      const digest = catalog.resolve(request.image ?? { hostId: '', reference: '' });
      catalog.tag(digest, request.tag);
      return catalog.wire(digest);
    }),
    RemoveImage: unary(method.removeImage, (ref) => catalog.remove(ref)),
    PruneImages: unary(method.pruneImages, () => catalog.prune()),
  };
}

/**
 * An in-memory image catalog with the host's error codes, as extra methods for `fakeHost`.
 * `hooks.onLoadChunk(count)` runs as each data chunk arrives; `hooks.saveFault` makes a save fail
 * after its first chunk; `hooks.holdSave` keeps a save open after its first chunk.
 * @param {Hooks} [hooks]
 */
export function imageCatalog(hooks = {}) {
  const catalog = new Catalog();
  /** @type {Record['loads']} */
  const loads = [];
  const record = { loads, state: { cancelled: 0, savedChunks: 0 } };
  const definitions = {
    LoadImage: definition(method.loadImage, true, false),
    SaveImage: definition(method.saveImage, false, true),
    ListImages: definition(method.listImages, false, false),
    InspectImage: definition(method.inspectImage, false, false),
    TagImage: definition(method.tagImage, false, false),
    RemoveImage: definition(method.removeImage, false, false),
    PruneImages: definition(method.pruneImages, false, false),
  };
  return {
    catalog,
    ...record,
    extra: {
      definitions,
      implementations: {
        LoadImage: loadImage(catalog, hooks, record),
        SaveImage: saveImage(catalog, hooks, record),
        ...unaryHandlers(catalog, hooks),
      },
    },
  };
}

const refuse = (/** @type {string} */ what) => {
  throw new Fail(
    status.FAILED_PRECONDITION,
    `unsupported for image machines: a machine booted from an image cannot be ${what}`,
    'unsupported_for_image_machines',
  );
};

/**
 * Start from an image with the host's codes: exactly one of disk and image, an unknown image is
 * NOT_FOUND, an image machine takes no network or mounts and cannot be sealed, forked or snapshotted.
 * @param {Catalog} catalog
 * @returns {Partial<import('./machines-host.mjs').Handlers>}
 */
export function imageMachineHandlers(catalog) {
  /** @type {Set<string>} */
  const fromImage = new Set();
  return {
    negotiate: () => ({
      systemDisks: true,
      images: true,
      hostId,
      maxArchiveBytes,
      liveDiskCapture: true,
      memoryCheckpoint: true,
    }),
    start: (r) => {
      if ((r.diskId !== '') === (r.image !== undefined))
        throw new Fail(status.INVALID_ARGUMENT, 'exactly one of disk_id and image');
      if (!r.image) return wire('m-disk', MachineState.RUNNING, r.name);
      const digest = catalog.resolve(r.image);
      if (r.network || r.mounts.length > 0)
        throw new Fail(
          status.FAILED_PRECONDITION,
          'unsupported for image machines: network, mounts',
          'unsupported_for_image_machines',
        );
      const id = `m-image-${fromImage.size + 1}`;
      fromImage.add(id);
      catalog.markInUse(digest);
      return { ...wire(id, MachineState.RUNNING, r.name), diskId: '', imageDigest: digest };
    },
    seal: (r) =>
      fromImage.has(r.machineId)
        ? refuse('sealed')
        : { diskId: r.diskId, parentId: 'base', digest: 'cd34' },
    fork: (r) =>
      fromImage.has(r.source) ? refuse('forked') : wire('m-fork', MachineState.RUNNING, r.name),
    snapshot: (r) => (fromImage.has(r.source) ? refuse('snapshotted') : stored(r.name, r.source)),
  };
}

/**
 * A fake host that serves the image catalog.
 * @param {Hooks} [hooks]
 * @param {Partial<import('./machines-host.mjs').Handlers> | ((catalog: Catalog) => Partial<import('./machines-host.mjs').Handlers>)} [handlers]
 */
export async function imageHost(hooks, handlers = {}) {
  const served = imageCatalog(hooks);
  const host = await fakeHost(
    {
      negotiate: () => ({ systemDisks: true, images: true, hostId, maxArchiveBytes }),
      ...(typeof handlers === 'function' ? handlers(served.catalog) : handlers),
    },
    served.extra,
  );
  const { catalog, loads, state } = served;
  return {
    ...host,
    catalog: Object.assign(catalog, {
      loads,
      state,
      has: (/** @type {string} */ d) => catalog.images.has(d),
    }),
  };
}
