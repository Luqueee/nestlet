import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { create, fromBinary, toBinary } from '@bufbuild/protobuf';
import { Server, ServerCredentials, status } from '@grpc/grpc-js';
import { hostConnector } from '../dist/host/index.js';
import { writeConfig } from '../dist/host/startup.js';
import { validate } from '../dist/host/config.js';
import { HostRpcError } from '../dist/rpc/connection.js';
import {
  FailureKind,
  WorkspaceRefSchema,
  WorkspaceState,
  WorkspaceStatusSchema,
} from '../dist/generated/workspaces_pb.js';

await test('writes the explicit backend and rejects missing or unknown kinds', async () => {
  const directory = await mkdtemp(join(tmpdir(), 'nestlet-config-'));
  const host = {
    executable: '/host',
    assets: {
      kernel: '/kernel',
      initramfs: '/initramfs',
      bootImage: '/boot',
      blankDisk: '/blank',
      cacheDir: '/cache',
      mkfsExt4: '/mkfs',
    },
    backend: { kind: 'qemu', qemu: '/qemu', qemuImg: '/qemu-img' },
    images: { image: '/image' },
  };
  try {
    const { config } = await writeConfig(host, directory);
    /** @type {unknown} */
    const data = JSON.parse(await readFile(config, 'utf8'));
    assert.ok(data && typeof data === 'object' && 'backend' in data && 'assets' in data);
    assert.deepEqual(data.backend, { kind: 'qemu', qemu: '/qemu', qemu_img: '/qemu-img' });
    assert.ok(data.assets && typeof data.assets === 'object');
    assert.ok(!('qemu' in data.assets || 'qemu_img' in data.assets));
    if (process.platform === 'linux' && process.arch === 'x64') {
      await assert.rejects(
        validate({ ...host, backend: undefined }),
        /Invalid Nestlet host configuration/,
      );
      await assert.rejects(
        validate({ ...host, backend: { kind: 'unknown' } }),
        /Invalid Nestlet host configuration/,
      );
    }
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});

await test('rejects invalid borrowed socket targets before connecting', async () => {
  const signal = new AbortController().signal;
  await assert.rejects(
    hostConnector({ socketPath: '/tmp/invalid\0socket' })(signal),
    /Invalid Nestlet socket path/,
  );
  await assert.rejects(
    hostConnector({ socketPath: '/tmp/socket', host: {} })(signal),
    /Invalid Nestlet socket path/,
  );
});

/** @type {import('@grpc/grpc-js').MethodDefinition<import('../dist/generated/workspaces_pb.js').WorkspaceRef, import('../dist/generated/workspaces_pb.js').WorkspaceStatus>} */
const inspect = {
  path: '/nestlet.host.v1.Workspaces/Inspect',
  requestStream: false,
  responseStream: false,
  requestSerialize: (value) => Buffer.from(toBinary(WorkspaceRefSchema, value)),
  requestDeserialize: (value) => fromBinary(WorkspaceRefSchema, value),
  responseSerialize: (value) => Buffer.from(toBinary(WorkspaceStatusSchema, value)),
  responseDeserialize: (value) => fromBinary(WorkspaceStatusSchema, value),
};
/** @type {import('@grpc/grpc-js').handleUnaryCall<import('../dist/generated/workspaces_pb.js').WorkspaceRef, import('../dist/generated/workspaces_pb.js').WorkspaceStatus>} */
const inspectWorkspace = (call, callback) => {
  if (call.request.workspaceId === 'error')
    callback({ code: status.UNAVAILABLE, message: 'secret host detail' });
  else
    callback(
      null,
      create(WorkspaceStatusSchema, {
        workspaceId: call.request.workspaceId,
        state: WorkspaceState.RUNNING,
        endpoint: { host: '127.0.0.1', port: 4321 },
        primaryFailure: { kind: FailureKind.PREPARATION, message: 'secret failure detail' },
      }),
    );
};
await test('borrowed host validates status and preserves sanitized RPC codes', async () => {
  const directory = await mkdtemp(join(tmpdir(), 'nestlet-test-'));
  const socket = join(directory, 'host.sock');
  const server = new Server();
  server.addService({ Inspect: inspect }, { Inspect: inspectWorkspace });
  try {
    await new Promise((resolve, reject) =>
      server.bindAsync(`unix:${socket}`, ServerCredentials.createInsecure(), (error) =>
        error ? reject(error) : resolve(),
      ),
    );
    const connection = await hostConnector({ socketPath: socket })(new AbortController().signal);
    try {
      assert.deepEqual(await connection.inspect('id', new AbortController().signal), {
        state: 'running',
        endpoint: { host: '127.0.0.1', port: 4321 },
        primaryFailure: 'Nestlet failure kind 1',
      });
      await assert.rejects(
        connection.inspect('error', new AbortController().signal),
        (error) =>
          error instanceof HostRpcError && error.code === 14 && !error.message.includes('secret'),
      );
    } finally {
      await connection.close({ retain: false });
    }
  } finally {
    server.forceShutdown();
    await rm(directory, { recursive: true, force: true });
  }
});
