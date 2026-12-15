import test from 'node:test';
import assert from 'node:assert/strict';
import { chmod, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { create, fromBinary, toBinary } from '@bufbuild/protobuf';
import { Server, ServerCredentials, status } from '@grpc/grpc-js';
import { hostConnector } from '../../dist/host/index.js';
import { writeConfig } from '../../dist/host/startup.js';
import { validate } from '../../dist/host/config.js';
import { HostRpcError } from '../../dist/rpc/connection.js';
import {
  FailureKind,
  GetWorkspaceRequestSchema,
  WorkspaceState,
  WorkspaceSchema,
} from '../../dist/generated/workspaces_pb.js';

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

const linuxX64 = { platform: 'linux', arch: 'x64', kvm: '/dev/null' };
const macArm64 = { platform: 'darwin', arch: 'arm64', kvm: '/nonexistent/kvm' };

/**
 * A host description whose paths all exist, with the given backend.
 * @param {import('../../dist/model/core.js').HostBackend} backend
 */
async function hostWith(backend) {
  const directory = await mkdtemp(join(tmpdir(), 'nestlet-backend-'));
  const file = async (/** @type {string} */ name, /** @type {number} */ mode) => {
    const path = join(directory, name);
    await writeFile(path, '#!/bin/sh\n', { mode });
    await chmod(path, mode);
    return path;
  };
  const cacheDir = join(directory, 'cache');
  const image = join(directory, 'image');
  await mkdir(cacheDir);
  await mkdir(image);
  return {
    directory,
    host: {
      executable: await file('host', 0o755),
      assets: {
        kernel: await file('kernel', 0o644),
        initramfs: await file('initramfs', 0o644),
        bootImage: await file('boot', 0o644),
        blankDisk: await file('blank', 0o644),
        cacheDir,
      },
      backend,
      images: { image },
    },
    file,
  };
}

await test('the vz backend is written as kind and helper, and only that', async () => {
  const { directory, host } = await hostWith({ kind: 'vz', helper: '/h/nestlet-vz-helper' });
  try {
    const { config } = await writeConfig(host, directory);
    /** @type {unknown} */
    const data = JSON.parse(await readFile(config, 'utf8'));
    assert.ok(data && typeof data === 'object' && 'backend' in data);
    assert.deepEqual(data.backend, { kind: 'vz', helper: '/h/nestlet-vz-helper' });
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});

await test('each backend is accepted only on a host that can run it', async () => {
  const vz = await hostWith({ kind: 'vz', helper: '/placeholder' });
  const helper = await vz.file('helper', 0o755);
  /** @type {typeof vz.host} */
  const vzHost = { ...vz.host, backend: { kind: 'vz', helper } };
  /** @type {typeof vz.host} */
  const qemuHost = { ...vz.host, backend: { kind: 'qemu' } };
  try {
    await validate(vzHost, macArm64);
    await validate(qemuHost, linuxX64);
    for (const environment of [
      linuxX64,
      { platform: 'linux', arch: 'arm64', kvm: '/dev/null' },
      { platform: 'darwin', arch: 'x64', kvm: '/dev/null' },
    ])
      await assert.rejects(validate(vzHost, environment), /vz backend requires macOS arm64/);
    for (const environment of [
      macArm64,
      { platform: 'linux', arch: 'arm64', kvm: '/dev/null' },
      { platform: 'darwin', arch: 'x64', kvm: '/dev/null' },
    ])
      await assert.rejects(validate(qemuHost, environment), /qemu backend requires Linux x64/);
    await assert.rejects(
      validate(qemuHost, { ...linuxX64, kvm: '/nonexistent/kvm' }),
      /accessible \/dev\/kvm/,
    );
  } finally {
    await rm(vz.directory, { recursive: true, force: true });
  }
});

await test('a vz helper must be an absolute executable and the backends do not mix', async () => {
  const { directory, host, file } = await hostWith({ kind: 'vz', helper: '/placeholder' });
  const plain = await file('not-executable', 0o644);
  const helper = await file('helper', 0o755);
  const invalidHost = /Invalid Nestlet host configuration/;
  try {
    for (const bad of ['relative/helper', join(directory, 'missing'), plain, directory, '', '\0'])
      await assert.rejects(
        validate({ ...host, backend: { kind: 'vz', helper: bad } }, macArm64),
        /Invalid (or inaccessible )?Nestlet host path/,
        bad,
      );
    await assert.rejects(
      validate({ ...host, backend: { kind: 'vz', helper: undefined } }, macArm64),
      invalidHost,
    );
    await assert.rejects(
      validate({ ...host, backend: { kind: 'vz', helper, qemu: helper } }, macArm64),
      invalidHost,
    );
    await assert.rejects(
      validate({ ...host, backend: { kind: 'vz', helper, qemuImg: helper } }, macArm64),
      invalidHost,
    );
    await assert.rejects(
      validate({ ...host, backend: { kind: 'qemu', helper } }, linuxX64),
      invalidHost,
    );
    await assert.rejects(validate({ ...host, backend: { kind: 'other' } }, macArm64), invalidHost);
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

/** @type {import('@grpc/grpc-js').MethodDefinition<import('../../dist/generated/workspaces_pb.js').GetWorkspaceRequest, import('../../dist/generated/workspaces_pb.js').Workspace>} */
const inspect = {
  path: '/nestlet.host.v1.WorkspacesService/GetWorkspace',
  requestStream: false,
  responseStream: false,
  requestSerialize: (value) => Buffer.from(toBinary(GetWorkspaceRequestSchema, value)),
  requestDeserialize: (value) => fromBinary(GetWorkspaceRequestSchema, value),
  responseSerialize: (value) => Buffer.from(toBinary(WorkspaceSchema, value)),
  responseDeserialize: (value) => fromBinary(WorkspaceSchema, value),
};
/** @type {import('@grpc/grpc-js').handleUnaryCall<import('../../dist/generated/workspaces_pb.js').GetWorkspaceRequest, import('../../dist/generated/workspaces_pb.js').Workspace>} */
const inspectWorkspace = (call, callback) => {
  if (call.request.workspaceId === 'error')
    callback({ code: status.UNAVAILABLE, message: 'secret host detail' });
  else
    callback(
      null,
      create(WorkspaceSchema, {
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
        primaryFailure: 'preparation',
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
