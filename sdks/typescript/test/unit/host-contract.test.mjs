import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { create, fromBinary, toBinary } from '@bufbuild/protobuf';
import { Server, ServerCredentials, status } from '@grpc/grpc-js';
import { UnsupportedHostError, createNestletClient } from '../../dist/index.js';
import { hostConnector } from '../../dist/host/index.js';
import {
  GetWorkspaceRequestSchema,
  WorkspaceState,
  WorkspaceSchema,
} from '../../dist/generated/workspaces_pb.js';
import { MachineState } from '../../dist/generated/machines_pb.js';
import { Fail, fakeHost, kind, stored, wire } from '../support/machines-host.mjs';
import { methods, typeName } from '../support/methods.mjs';

const inspect = {
  path: '/nestlet.host.v1.WorkspacesService/GetWorkspace',
  requestStream: false,
  responseStream: false,
  requestSerialize: (
    /** @type {import('@bufbuild/protobuf').MessageShape<typeof GetWorkspaceRequestSchema>} */ v,
  ) => Buffer.from(toBinary(GetWorkspaceRequestSchema, v)),
  requestDeserialize: (/** @type {Buffer} */ b) => fromBinary(GetWorkspaceRequestSchema, b),
  responseSerialize: (
    /** @type {import('@bufbuild/protobuf').MessageShape<typeof WorkspaceSchema>} */ v,
  ) => Buffer.from(toBinary(WorkspaceSchema, v)),
  responseDeserialize: (/** @type {Buffer} */ b) => fromBinary(WorkspaceSchema, b),
};

/** @type {import('@grpc/grpc-js').handleUnaryCall<import('../../dist/generated/workspaces_pb.js').GetWorkspaceRequest, import('../../dist/generated/workspaces_pb.js').Workspace>} */
const inspectWorkspace = (call, callback) =>
  callback(
    null,
    create(WorkspaceSchema, {
      workspaceId: call.request.workspaceId,
      state: WorkspaceState.RUNNING,
      endpoint: { host: '127.0.0.1', port: 4321 },
    }),
  );

await test('a v1-only peer rejects machine operations and keeps serving leases', async () => {
  const directory = await mkdtemp(join(tmpdir(), 'nestlet-v1-'));
  const socket = join(directory, 'host.sock');
  const server = new Server();
  server.addService({ Inspect: inspect }, { Inspect: inspectWorkspace });
  await new Promise((resolve, reject) =>
    server.bindAsync(`unix:${socket}`, ServerCredentials.createInsecure(), (error) =>
      error ? reject(error) : resolve(undefined),
    ),
  );
  const client = createNestletClient({ socketPath: socket });
  try {
    const { machines } = client;
    await assert.rejects(machines.negotiate(), UnsupportedHostError);
    await assert.rejects(machines.openDisk('base'), UnsupportedHostError);
    await assert.rejects(machines.createVolume('v', 1), UnsupportedHostError);
    await assert.rejects(machines.openSnapshot('s'), UnsupportedHostError);
    await assert.rejects(machines.builder().system('base').start(), UnsupportedHostError);
    const connection = await hostConnector({ socketPath: socket })(new AbortController().signal);
    try {
      const reply = await connection.inspect('w', new AbortController().signal);
      assert.equal(reply.state, 'running');
    } finally {
      await connection.close({ retain: false });
    }
  } finally {
    await client.close();
    server.forceShutdown();
    await rm(directory, { recursive: true, force: true });
  }
});

await test('a host without system disks refuses disk operations before any request', async () => {
  const host = await fakeHost({
    negotiate: () => ({ systemDisks: false, liveDiskCapture: true, memoryCheckpoint: true }),
  });
  try {
    const { machines } = host.client;
    await assert.rejects(machines.openDisk('base'), kind('failed-precondition'));
    await assert.rejects(machines.builder().system('base').start(), kind('failed-precondition'));
    assert.deepEqual([host.requests.openDisk, host.requests.start], [[], []]);
  } finally {
    await host.close();
  }
});

await test('every capability the host denies refuses its operations before any request', async () => {
  const host = await fakeHost({
    negotiate: () => ({
      systemDisks: true,
      volumes: false,
      memoryCheckpoint: false,
      liveDiskCapture: false,
    }),
  });
  try {
    const { machines } = host.client;
    const machine = await machines.builder().system('base').start();
    await assert.rejects(machines.createVolume('v', 1), kind('failed-precondition'));
    await assert.rejects(machine.snapshot('s'), kind('failed-precondition'));
    await assert.rejects(machines.restore('s'), kind('failed-precondition'));
    await assert.rejects(machine.fork(), kind('failed-precondition'));
    assert.deepEqual(
      [
        host.requests.createVolume,
        host.requests.snapshot,
        host.requests.restore,
        host.requests.fork,
      ],
      [[], [], [], []],
    );
  } finally {
    await host.close();
  }
});

const notFound = () => {
  throw new Fail(status.NOT_FOUND);
};

await test('stale or foreign handles map to not-found', async () => {
  const host = await fakeHost({
    exec: notFound,
    fork: notFound,
    snapshot: notFound,
    restore: notFound,
    openSnapshot: notFound,
    removeSnapshot: notFound,
    openVolume: notFound,
    removeVolume: notFound,
    start: (r) => {
      if (r.mounts.length) throw new Fail(status.NOT_FOUND);
      return wire('m-1', MachineState.RUNNING, r.name);
    },
  });
  try {
    const { machines } = host.client;
    const machine = await machines.builder().system('base').start();
    await assert.rejects(machine.exec('true'), kind('not-found'));
    await assert.rejects(machines.fork('ghost'), kind('not-found'));
    await assert.rejects(machine.snapshot('s'), kind('not-found'));
    await assert.rejects(machines.restore({ ...stored('s'), kind: 'snapshot' }), kind('not-found'));
    await assert.rejects(machines.openSnapshot('s'), kind('not-found'));
    await assert.rejects(machines.removeSnapshot('s'), kind('not-found'));
    await assert.rejects(machines.openVolume('v'), kind('not-found'));
    await assert.rejects(machines.removeVolume('v'), kind('not-found'));
    await assert.rejects(
      machines.builder().system('base').mount('v', '/v').start(),
      kind('not-found'),
    );
  } finally {
    await host.close();
  }
});

/**
 * A handler that loses its first reply for each request id: it records the machine and answers
 * UNAVAILABLE, and answers the retry with what it recorded.
 * @template T
 * @param {(request: { requestId: string, name?: string }) => T} make
 */
function lossy(make) {
  /** @type {Map<string, T>} */
  const done = new Map();
  return {
    done,
    handler: (/** @type {{ requestId: string, name?: string }} */ request) => {
      const known = done.get(request.requestId);
      if (known !== undefined) return known;
      done.set(request.requestId, make(request));
      throw new Fail(status.UNAVAILABLE);
    },
  };
}

await test('a lost reply is replayed with the same request id and yields one operation', async () => {
  const start = lossy((r) => wire('m-start', MachineState.RUNNING, r.name));
  const fork = lossy((r) => wire('m-fork', MachineState.RUNNING, r.name));
  const snapshot = lossy((r) => stored(r.name ?? 's'));
  const restore = lossy((r) => ({
    machine: wire('m-restored', MachineState.RUNNING, r.name),
    clockRefreshed: true,
    sharedIdentity: [],
  }));
  const host = await fakeHost({
    start: start.handler,
    fork: fork.handler,
    snapshot: snapshot.handler,
    restore: restore.handler,
  });
  try {
    const { machines } = host.client;
    const machine = await machines.builder().system('base').start();
    assert.equal(machine.id, 'm-start');
    assert.equal((await machine.fork()).id, 'm-fork');
    assert.equal((await machine.snapshot('s')).name, 's');
    assert.equal((await machines.restore('s')).id, 'm-restored');
    for (const [requests, replay] of /** @type {const} */ ([
      [host.requests.start, start],
      [host.requests.fork, fork],
      [host.requests.snapshot, snapshot],
      [host.requests.restore, restore],
    ])) {
      assert.equal(requests.length, 2);
      assert.equal(requests[0]?.requestId, requests[1]?.requestId);
      assert.equal(replay.done.size, 1);
    }
  } finally {
    await host.close();
  }
});

const conflict = () => {
  throw new Fail(status.ALREADY_EXISTS);
};

await test('a changed request under a reused id is already-exists and never retried', async () => {
  const host = await fakeHost({
    start: conflict,
    fork: conflict,
    snapshot: conflict,
    restore: conflict,
  });
  try {
    const { machines } = host.client;
    await assert.rejects(machines.builder().system('base').start(), kind('already-exists'));
    await assert.rejects(machines.fork('m-1'), kind('already-exists'));
    await assert.rejects(machines.snapshot('m-1', 's'), kind('already-exists'));
    await assert.rejects(machines.restore('s'), kind('already-exists'));
    assert.deepEqual(
      [host.requests.start, host.requests.fork, host.requests.snapshot, host.requests.restore].map(
        (requests) => requests.length,
      ),
      [1, 1, 1, 1],
    );
  } finally {
    await host.close();
  }
});

/** Serves only `NegotiateCapabilities`, under the given service name, answering with `reply`. */
async function negotiateOnly(/** @type {string} */ service, /** @type {object} */ reply) {
  const directory = await mkdtemp(join(tmpdir(), 'nestlet-version-'));
  const socket = join(directory, 'host.sock');
  const server = new Server();
  const { input, output } = methods.negotiate;
  server.addService(
    {
      Negotiate: {
        path: `/${service}/NegotiateCapabilities`,
        requestStream: false,
        responseStream: false,
        requestSerialize: (/** @type {object} */ v) => Buffer.from(toBinary(input, v)),
        requestDeserialize: (/** @type {Buffer} */ b) => fromBinary(input, b),
        responseSerialize: (/** @type {object} */ v) => Buffer.from(toBinary(output, v)),
        responseDeserialize: (/** @type {Buffer} */ b) => fromBinary(output, b),
      },
    },
    {
      Negotiate: (_call, callback) => {
        callback(null, create(output, reply));
      },
    },
  );
  await new Promise((resolve, reject) =>
    server.bindAsync(`unix:${socket}`, ServerCredentials.createInsecure(), (error) =>
      error ? reject(error) : resolve(undefined),
    ),
  );
  return {
    client: createNestletClient({ socketPath: socket }),
    async close() {
      await this.client.close();
      server.forceShutdown();
      await rm(directory, { recursive: true, force: true });
    },
  };
}

await test('a peer serving only another contract version is an unsupported host', async () => {
  const peer = await negotiateOnly('nestlet.host.v2.Machines', {
    systemDisks: true,
  });
  try {
    await assert.rejects(peer.client.machines.negotiate(), UnsupportedHostError);
    await assert.rejects(peer.client.machines.openDisk('base'), UnsupportedHostError);
  } finally {
    await peer.close();
  }
});

await test('a capability the peer advertises but does not implement is an unsupported host', async () => {
  const peer = await negotiateOnly(typeName, {
    systemDisks: true,
    volumes: true,
  });
  try {
    assert.equal((await peer.client.machines.negotiate()).volumes, true);
    await assert.rejects(peer.client.machines.createVolume('v', 1), UnsupportedHostError);
    await assert.rejects(peer.client.machines.openDisk('base'), UnsupportedHostError);
  } finally {
    await peer.close();
  }
});
