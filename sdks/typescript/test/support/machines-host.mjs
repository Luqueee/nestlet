import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { basename, join } from 'node:path';
import { create, fromBinary, toBinary } from '@bufbuild/protobuf';
import { Server, ServerCredentials } from '@grpc/grpc-js';
import { MachineConfigError, MachineError, createNestletClient } from '../../dist/index.js';
import { MachineState } from '../../dist/generated/machines_pb.js';
import { SnapshotKind } from '../../dist/generated/snapshot_pb.js';
import { Fail, statusOf } from './fail.mjs';
import { withOwner } from './owner-host.mjs';
import { methods, typeName } from './methods.mjs';
import { noRequests } from './requests.mjs';

export { Fail, statusOf };

/**
 * Where a fake host of `directory` listens; on Windows, Node can listen only on a named pipe.
 * @param {string} directory
 */
export const socketIn = (directory) =>
  process.platform === 'win32'
    ? `\\\\.\\pipe\\${basename(directory)}`
    : join(directory, 'host.sock');

/** @import { DescMessage, DescMethodUnary, MessageInitShape, MessageShape } from '@bufbuild/protobuf' */
/** @import { StatusObject } from '@grpc/grpc-js' */
/** @import { Owner } from './owner-host.mjs' */

/** The image catalog, file and build RPCs are served by `machines-images-host.mjs`, `machines-files-host.mjs` and `machines-build-host.mjs`. */
/** @typedef {'loadImage' | 'saveImage' | 'pullImage' | 'listImages' | 'inspectImage' | 'tagImage' | 'removeImage' | 'pruneImages' | 'readFile' | 'writeFile' | 'buildImage' | 'commitMachine'} ImageMethod */
/** @typedef {Omit<typeof methods, ImageMethod>} Methods */
/**
 * @template {keyof Methods} K
 * @typedef {(request: MessageShape<Methods[K]['input']>) => MessageInitShape<Methods[K]['output']>} Handler
 */
/** @typedef {{ [K in keyof Methods]: Handler<K> }} Handlers */
/** @typedef {{ [K in keyof Methods]: MessageShape<Methods[K]['input']>[] }} Requests */

/**
 * @template {DescMessage} I
 * @template {DescMessage} O
 * @param {DescMethodUnary<I, O>} method
 * @param {(request: MessageShape<I>) => MessageInitShape<O>} handler
 * @param {(request: MessageShape<I>) => void} record
 */
function entry(method, handler, record) {
  const definition = {
    path: `/${typeName}/${method.name}`,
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
      callback(statusOf(error));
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

export const stored = (
  /** @type {string} */ name,
  source = 'm-1',
  id = `s-${name}`,
  containsMemory = true,
) => ({
  name,
  id,
  sourceMachineId: source,
  diskId: 'base',
  createTime: { seconds: 1_700_000_000n, nanos: 0 },
  cpus: 2,
  memoryMib: 512,
  compatibility: [
    { property: 'qemu', value: '11.0' },
    { property: 'cpu', value: 'host' },
  ],
  containsMemory,
  sizeBytes: 4096n,
});

export const mib = 1n << 20n;
export const volumeReply = (
  /** @type {string} */ name,
  /** @type {string | undefined} */ path,
  mounted = false,
  id = `v-${name}`,
) => ({
  name,
  id,
  path: path ?? `/srv/nestlet/volumes/${name}`,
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
    tcpForward: true,
    liveDiskCapture: true,
    memoryCheckpoint: true,
    diskSnapshots: true,
    volumes: true,
    images: false,
    hostId: '',
    maxArchiveBytes: 0n,
    machineLeaseMs: 0,
  }),
  createVolume: (r) => volumeReply(r.name, r.path),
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
  snapshot: (r) => stored(r.name, r.source, undefined, r.kind === SnapshotKind.MEMORY),
  listSnapshots: () => ({ snapshots: [stored('s')], nextPageToken: '' }),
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
  own: (r) => wire(r.machineId, MachineState.RUNNING),
  destroy: (r) => wire(r.machineId, MachineState.DESTROYED),
};

/**
 * @typedef {{ definitions: Record<string, object>, implementations: Record<string, Function> }} Extra
 */

/** @param {Handlers} h @param {Requests} requests */
const volumeEntries = (h, requests) => ({
  CreateVolume: entry(methods.createVolume, h.createVolume, (r) => requests.createVolume.push(r)),
  OpenVolume: entry(methods.openVolume, h.openVolume, (r) => requests.openVolume.push(r)),
  RemoveVolume: entry(methods.removeVolume, h.removeVolume, (r) => requests.removeVolume.push(r)),
});

/** @param {Handlers} h @param {Requests} requests @param {string[]} order @param {Extra} extra */
function serve(h, requests, order, extra) {
  const rec = (/** @type {string} */ name) => () => order.push(name);
  const e = {
    Negotiate: entry(methods.negotiate, h.negotiate, (r) => {
      rec('Negotiate')();
      requests.negotiate.push(r);
    }),
    OpenDisk: entry(methods.openDisk, h.openDisk, (r) => requests.openDisk.push(r)),
    Start: entry(methods.start, h.start, (r) => {
      rec('Start')();
      requests.start.push(r);
    }),
    Inspect: entry(methods.inspect, h.inspect, (r) => requests.inspect.push(r)),
    Exec: entry(methods.exec, h.exec, (r) => requests.exec.push(r)),
    Fork: entry(methods.fork, h.fork, (r) => requests.fork.push(r)),
    Snapshot: entry(methods.snapshot, h.snapshot, (r) => requests.snapshot.push(r)),
    ListSnapshots: entry(methods.listSnapshots, h.listSnapshots, (r) =>
      requests.listSnapshots.push(r),
    ),
    OpenSnapshot: entry(methods.openSnapshot, h.openSnapshot, (r) => requests.openSnapshot.push(r)),
    RemoveSnapshot: entry(methods.removeSnapshot, h.removeSnapshot, (r) =>
      requests.removeSnapshot.push(r),
    ),
    Restore: entry(methods.restore, h.restore, (r) => {
      rec('Restore')();
      requests.restore.push(r);
    }),
    Stop: entry(methods.stop, h.stop, (r) => requests.stop.push(r)),
    Restart: entry(methods.restart, h.restart, (r) => requests.restart.push(r)),
    Seal: entry(methods.seal, h.seal, (r) => requests.seal.push(r)),
    Destroy: entry(methods.destroy, h.destroy, (r) => requests.destroy.push(r)),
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
 * An in-process MachinesService over a Unix socket. `handlers` override the defaults; the owner
 * streams clients opened are in `owners`.
 * @param {Partial<Handlers>} [handlers]
 * @param {Extra} [extra] more service methods, e.g. the streaming image catalog
 */
export async function fakeHost(handlers = {}, extra = { definitions: {}, implementations: {} }) {
  const directory = await mkdtemp(join(tmpdir(), 'nestlet-machines-'));
  const socket = socketIn(directory);
  const requests = noRequests();
  /** @type {Owner[]} */
  const owners = [];
  /** @type {string[]} */
  const order = [];
  const all = { ...defaults, ...handlers };
  const server = serve(all, requests, order, withOwner(all.own, requests.own, owners, extra));
  await new Promise((resolve, reject) =>
    server.bindAsync(`unix:${socket}`, ServerCredentials.createInsecure(), (error) =>
      error ? reject(error) : resolve(undefined),
    ),
  );
  const client = createNestletClient({ socketPath: socket });
  return {
    socket,
    requests,
    owners,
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
