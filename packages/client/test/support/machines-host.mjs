import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { create, fromBinary, toBinary } from '@bufbuild/protobuf';
import { Server, ServerCredentials } from '@grpc/grpc-js';
import { MachineConfigError, MachineError, createNestletClient } from '../../dist/index.js';
import { MachineState, Machines } from '../../dist/generated/machines_pb.js';

/** @import { DescMessage, DescMethodUnary, MessageInitShape, MessageShape } from '@bufbuild/protobuf' */
/** @import { StatusObject } from '@grpc/grpc-js' */

/** The image catalog, file and build RPCs are served by `machines-images-host.mjs`, `machines-files-host.mjs` and `machines-build-host.mjs`. */
/** @typedef {'loadImage' | 'saveImage' | 'pullImage' | 'listImages' | 'inspectImage' | 'tagImage' | 'removeImage' | 'pruneImages' | 'readFile' | 'writeFile' | 'buildImage' | 'commitMachine'} ImageMethod */
/** @typedef {Omit<typeof Machines.method, ImageMethod>} Methods */
/**
 * @template {keyof Methods} K
 * @typedef {(request: MessageShape<Methods[K]['input']>) => MessageInitShape<Methods[K]['output']>} Handler
 */
/** @typedef {{ [K in keyof Methods]: Handler<K> }} Handlers */
/** @typedef {{ [K in keyof Methods]: MessageShape<Methods[K]['input']>[] }} Requests */

/** A failure the fake host answers with; the message is host detail the client must not expose. */
export class Fail extends Error {
  /** @param {StatusObject['code']} code @param {string} [message] */
  constructor(code, message = 'secret host detail') {
    super(message);
    this.code = code;
  }
}

/**
 * @template {DescMessage} I
 * @template {DescMessage} O
 * @param {DescMethodUnary<I, O>} method
 * @param {(request: MessageShape<I>) => MessageInitShape<O>} handler
 * @param {(request: MessageShape<I>) => void} record
 */
function entry(method, handler, record) {
  const definition = {
    path: `/${Machines.typeName}/${method.name}`,
    requestStream: false,
    responseStream: false,
    requestSerialize: (/** @type {MessageShape<I>} */ v) => Buffer.from(toBinary(method.input, v)),
    requestDeserialize: (/** @type {Buffer} */ b) => fromBinary(method.input, b),
    responseSerialize: (/** @type {MessageShape<O>} */ v) =>
      Buffer.from(toBinary(method.output, v)),
    responseDeserialize: (/** @type {Buffer} */ b) => fromBinary(method.output, b),
  };
  /**
   * @param {{ request: MessageShape<I> }} call
   * @param {(error: Partial<StatusObject> | null, reply?: MessageShape<O>) => void} callback
   */
  const implementation = (call, callback) => {
    record(call.request);
    try {
      callback(null, create(method.output, handler(call.request)));
    } catch (error) {
      if (!(error instanceof Fail)) throw error;
      callback({ code: error.code, message: error.message });
    }
  };
  return { definition, implementation };
}

export const wire = (/** @type {string} */ id, /** @type {MachineState} */ state, name = '') => ({
  machineId: id,
  name,
  diskId: 'base',
  state,
});

export const stored = (/** @type {string} */ name, source = 'm-1', id = `s-${name}`) => ({
  name,
  id,
  sourceMachineId: source,
  diskId: 'base',
  createdUnixMs: 1_700_000_000_000n,
  cpus: 2,
  memoryMib: 512,
  compatibility: [
    { property: 'qemu', value: '11.0' },
    { property: 'cpu', value: 'host' },
  ],
  containsMemory: true,
});

export const mib = 1n << 20n;
export const volumeReply = (
  /** @type {string} */ name,
  size = 64n * mib,
  mounted = false,
  id = `v-${name}`,
) => ({
  name,
  id,
  sizeBytes: size,
  mounted,
});

/** @type {Handlers} */
const defaults = {
  negotiate: () => ({
    systemDisks: true,
    bridgeNetwork: true,
    bridges: ['br0'],
    defaultBridge: 'br0',
    natNetwork: true,
    liveDiskCapture: true,
    memoryCheckpoint: true,
    volumes: true,
    maxVolumeBytes: 1024n * mib,
    images: false,
    hostId: '',
    maxArchiveBytes: 0n,
    machineLeaseMs: 0,
  }),
  createVolume: (r) => volumeReply(r.name, r.sizeBytes),
  openVolume: (r) => volumeReply(r.name),
  removeVolume: (r) => volumeReply(r.name),
  openDisk: (r) => ({ diskId: r.diskId, parentId: 'root', digest: 'ab12' }),
  start: (r) => wire('m-1', MachineState.RUNNING, r.name),
  inspect: (r) => wire(r.machineId, MachineState.STOPPED),
  exec: () => ({
    outcome: { case: 'code', value: 3 },
    stdout: new Uint8Array([111, 107]),
    stderr: new Uint8Array(),
    stdoutTruncated: true,
  }),
  fork: (r) => wire('m-fork', MachineState.RUNNING, r.name),
  snapshot: (r) => stored(r.name, r.source),
  openSnapshot: (r) => stored(r.name),
  removeSnapshot: (r) => stored(r.name),
  restore: (r) => ({
    machine: wire('m-restored', MachineState.RUNNING, r.name),
    clockRefreshed: true,
    sharedIdentity: ['machine-id', 'boot-id'],
  }),
  stop: (r) => wire(r.machineId, MachineState.STOPPED),
  restart: (r) => wire(r.machineId, MachineState.RUNNING),
  seal: (r) => ({ diskId: r.diskId, parentId: 'base', digest: 'cd34' }),
  renew: (r) => wire(r.machineId, MachineState.RUNNING),
  destroy: (r) => wire(r.machineId, MachineState.DESTROYED),
};

/**
 * @typedef {{ definitions: Record<string, object>, implementations: Record<string, Function> }} Extra
 */

/** @param {Handlers} h @param {Requests} requests */
const volumeEntries = (h, requests) => ({
  CreateVolume: entry(Machines.method.createVolume, h.createVolume, (r) =>
    requests.createVolume.push(r),
  ),
  OpenVolume: entry(Machines.method.openVolume, h.openVolume, (r) => requests.openVolume.push(r)),
  RemoveVolume: entry(Machines.method.removeVolume, h.removeVolume, (r) =>
    requests.removeVolume.push(r),
  ),
});

/** @param {Handlers} h @param {Requests} requests @param {string[]} order @param {Extra} extra */
function serve(h, requests, order, extra) {
  const rec = (/** @type {string} */ name) => () => order.push(name);
  const e = {
    Negotiate: entry(Machines.method.negotiate, h.negotiate, (r) => {
      rec('Negotiate')();
      requests.negotiate.push(r);
    }),
    OpenDisk: entry(Machines.method.openDisk, h.openDisk, (r) => requests.openDisk.push(r)),
    Start: entry(Machines.method.start, h.start, (r) => {
      rec('Start')();
      requests.start.push(r);
    }),
    Inspect: entry(Machines.method.inspect, h.inspect, (r) => requests.inspect.push(r)),
    Exec: entry(Machines.method.exec, h.exec, (r) => requests.exec.push(r)),
    Fork: entry(Machines.method.fork, h.fork, (r) => requests.fork.push(r)),
    Snapshot: entry(Machines.method.snapshot, h.snapshot, (r) => requests.snapshot.push(r)),
    OpenSnapshot: entry(Machines.method.openSnapshot, h.openSnapshot, (r) =>
      requests.openSnapshot.push(r),
    ),
    RemoveSnapshot: entry(Machines.method.removeSnapshot, h.removeSnapshot, (r) =>
      requests.removeSnapshot.push(r),
    ),
    Restore: entry(Machines.method.restore, h.restore, (r) => {
      rec('Restore')();
      requests.restore.push(r);
    }),
    Stop: entry(Machines.method.stop, h.stop, (r) => requests.stop.push(r)),
    Restart: entry(Machines.method.restart, h.restart, (r) => requests.restart.push(r)),
    Seal: entry(Machines.method.seal, h.seal, (r) => requests.seal.push(r)),
    Renew: entry(Machines.method.renew, h.renew, (r) => requests.renew.push(r)),
    Destroy: entry(Machines.method.destroy, h.destroy, (r) => requests.destroy.push(r)),
    ...volumeEntries(h, requests),
  };
  const server = new Server();
  /** @param {'definition' | 'implementation'} key @param {Record<string, object>} more */
  const merged = (key, more) => ({
    ...Object.fromEntries(Object.entries(e).map(([name, item]) => [name, item[key]])),
    ...more,
  });
  server.addService(
    merged('definition', extra.definitions),
    merged('implementation', extra.implementations),
  );
  return server;
}

/**
 * An in-process Machines service over a Unix socket. `handlers` override the defaults.
 * @param {Partial<Handlers>} [handlers]
 * @param {Extra} [extra] more service methods, e.g. the streaming image catalog
 */
export async function fakeHost(handlers = {}, extra = { definitions: {}, implementations: {} }) {
  const directory = await mkdtemp(join(tmpdir(), 'nestlet-machines-'));
  const socket = join(directory, 'host.sock');
  /** @type {Requests} */
  const requests = {
    negotiate: [],
    openDisk: [],
    start: [],
    inspect: [],
    exec: [],
    fork: [],
    snapshot: [],
    openSnapshot: [],
    removeSnapshot: [],
    restore: [],
    stop: [],
    restart: [],
    seal: [],
    destroy: [],
    renew: [],
    createVolume: [],
    openVolume: [],
    removeVolume: [],
  };
  /** @type {string[]} */
  const order = [];
  const server = serve({ ...defaults, ...handlers }, requests, order, extra);
  await new Promise((resolve, reject) =>
    server.bindAsync(`unix:${socket}`, ServerCredentials.createInsecure(), (error) =>
      error ? reject(error) : resolve(undefined),
    ),
  );
  const client = createNestletClient({ socketPath: socket });
  return {
    socket,
    requests,
    order,
    client,
    async close() {
      await client.close();
      server.forceShutdown();
      await rm(directory, { recursive: true, force: true });
    },
  };
}

export const field = (/** @type {string} */ name) => (/** @type {unknown} */ error) =>
  error instanceof MachineConfigError && error.field === name;
export const kind = (/** @type {string} */ name) => (/** @type {unknown} */ error) =>
  error instanceof MachineError && error.kind === name;
