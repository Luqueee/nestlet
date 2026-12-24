import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fromBinary, toBinary } from '@bufbuild/protobuf';
import { Server, ServerCredentials } from '@grpc/grpc-js';
import { storageOptions } from '../../dist/host/embedded.js';
import { hostConnector } from '../../dist/host/index.js';
import { createNestletClient, HostSetupError } from '../../dist/index.js';
import { HostRpcError } from '../../dist/rpc/connection.js';
import { GetMachineRequestSchema, MachineSchema } from '../../dist/generated/machine_pb.js';
import { socketIn } from '../support/machines-host.mjs';

await test('rejects invalid borrowed socket targets before connecting', async () => {
  const signal = new AbortController().signal;
  await assert.rejects(
    hostConnector({ socketPath: '/tmp/invalid\0socket' })(signal),
    /Invalid Nestlet socket path/,
  );
  await assert.rejects(hostConnector({ socketPath: 'relative' })(signal), /Invalid Nestlet socket/);
});

await test('a system without the embedded runtime says how to use an installed host', async (t) => {
  const platform = Object.getOwnPropertyDescriptor(process, 'platform');
  assert.ok(platform);
  t.after(() => Object.defineProperty(process, 'platform', platform));
  for (const value of ['win32', 'darwin']) {
    Object.defineProperty(process, 'platform', { ...platform, value });
    await assert.rejects(
      hostConnector()(new AbortController().signal),
      (error) =>
        error instanceof HostSetupError &&
        /on macOS and Windows .*`nestlet daemon install`.*NESTLET_SOCKET/.test(error.message),
    );
  }
});

await test('embedded storage options are rejected together with an external host', async () => {
  const signal = new AbortController().signal;
  for (const options of [{ dataDir: '/srv/nestlet' }, { imageCacheLimitMiB: 1024 }])
    await assert.rejects(
      hostConnector({ socketPath: '/nonexistent/host.sock', ...options })(signal),
      /belong to the embedded runtime/,
    );
});

await test('embedded storage options are validated and left to the runtime when absent', () => {
  assert.deepEqual(storageOptions({}), {});
  assert.deepEqual(storageOptions({ dataDir: 'state', imageCacheLimitMiB: 2 }), {
    dataDir: join(process.cwd(), 'state'),
    imageCacheLimit: 2n << 20n,
  });
  for (const dataDir of ['', 'a\0b'])
    assert.throws(() => storageOptions({ dataDir }), /`dataDir` must be/);
  for (const imageCacheLimitMiB of [0, -1, 1.5, NaN])
    assert.throws(() => storageOptions({ imageCacheLimitMiB }), /positive integer/);
});

await test('disk import rejects an external host before accessing its socket or source', async () => {
  const client = createNestletClient({ socketPath: '/nonexistent/host.sock' });
  try {
    await assert.rejects(
      client.machines.importSystemDisk({
        path: '/nonexistent/source.qcow2',
        id: 'base',
        role: 'server',
      }),
      /requires an embedded client/,
    );
  } finally {
    await client.close();
  }
});

await test('the unsupported host option fails and a bare client contacts nothing', async () => {
  assert.throws(
    () => createNestletClient({ host: { executable: '/x' } }),
    /`host` option is unsupported/,
  );
  const client = createNestletClient();
  await client.close();
});

/** @type {import('@grpc/grpc-js').MethodDefinition<import('../../dist/generated/machine_pb.js').GetMachineRequest, import('../../dist/generated/machine_pb.js').Machine>} */
const getMachine = {
  path: '/nestlet.machines.v1.MachinesService/GetMachine',
  requestStream: false,
  responseStream: false,
  requestSerialize: (value) => Buffer.from(toBinary(GetMachineRequestSchema, value)),
  requestDeserialize: (value) => fromBinary(GetMachineRequestSchema, value),
  responseSerialize: (value) => Buffer.from(toBinary(MachineSchema, value)),
  responseDeserialize: (value) => fromBinary(MachineSchema, value),
};

await test('borrowed host probe preserves sanitized RPC codes', async () => {
  const directory = await mkdtemp(join(tmpdir(), 'nestlet-test-'));
  const socket = socketIn(directory);
  const server = new Server();
  let code = 5;
  server.addService(
    { GetMachine: getMachine },
    {
      GetMachine: (
        /** @type {unknown} */ _call,
        /** @type {(error: { code: number, message: string }) => void} */ callback,
      ) => callback({ code, message: 'secret host detail' }),
    },
  );
  try {
    await new Promise((resolve, reject) =>
      server.bindAsync(`unix:${socket}`, ServerCredentials.createInsecure(), (error) =>
        error ? reject(error) : resolve(),
      ),
    );
    const connection = await hostConnector({ socketPath: socket })(new AbortController().signal);
    try {
      for (const expected of [5, 14]) {
        code = expected;
        await assert.rejects(
          connection.probe(new AbortController().signal),
          (error) =>
            error instanceof HostRpcError &&
            error.code === expected &&
            !error.message.includes('secret'),
        );
      }
    } finally {
      await connection.close();
    }
  } finally {
    server.forceShutdown();
    await rm(directory, { recursive: true, force: true });
  }
});
