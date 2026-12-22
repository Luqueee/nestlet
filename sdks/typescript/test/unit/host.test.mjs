import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fromBinary, toBinary } from '@bufbuild/protobuf';
import { Server, ServerCredentials } from '@grpc/grpc-js';
import { hostConnector } from '../../dist/host/index.js';
import { createNestletClient } from '../../dist/index.js';
import { HostRpcError } from '../../dist/rpc/connection.js';
import { GetMachineRequestSchema, MachineSchema } from '../../dist/generated/machine_pb.js';

await test('rejects invalid borrowed socket targets before connecting', async () => {
  const signal = new AbortController().signal;
  await assert.rejects(
    hostConnector({ socketPath: '/tmp/invalid\0socket' })(signal),
    /Invalid Nestlet socket path/,
  );
  await assert.rejects(hostConnector({ socketPath: 'relative' })(signal), /Invalid Nestlet socket/);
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
  const socket = join(directory, 'host.sock');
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
