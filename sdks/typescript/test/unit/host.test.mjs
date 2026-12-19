import test from 'node:test';
import assert from 'node:assert/strict';
import { chmod, mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fromBinary, toBinary } from '@bufbuild/protobuf';
import { Server, ServerCredentials } from '@grpc/grpc-js';
import { hostConnector } from '../../dist/host/index.js';
import { hostCommand } from '../../dist/host/managed.js';
import { HostSetupError, createNestletClient } from '../../dist/index.js';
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

await test('the removed host option fails loudly and a bare client contacts nothing', async () => {
  assert.throws(
    () => createNestletClient({ host: { executable: '/x' } }),
    /`host` option was removed in 0\.4\.0/,
  );
  const saved = { PATH: process.env.PATH, XDG_RUNTIME_DIR: process.env.XDG_RUNTIME_DIR };
  const empty = await mkdtemp(join(tmpdir(), 'nestlet-test-'));
  process.env.PATH = empty;
  process.env.XDG_RUNTIME_DIR = empty;
  try {
    const client = createNestletClient();
    await client.close();
  } finally {
    restore(saved);
    await rm(empty, { recursive: true, force: true });
  }
});

/** @param {Record<string, string | undefined>} saved */
function restore(saved) {
  for (const [key, value] of Object.entries(saved)) {
    if (value === undefined) delete process.env[key];
    else process.env[key] = value;
  }
}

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

const missing = () => {
  throw new Error('not installed');
};

await test('hostCommand prefers PATH, then the engine, else nothing', async () => {
  const root = await mkdtemp(join(tmpdir(), 'nestlet-test-'));
  const bin = join(root, 'bin');
  const engine = join(root, 'engine');
  await mkdir(bin);
  await mkdir(join(engine, 'bin'), { recursive: true });
  await writeFile(join(engine, 'package.json'), '{}');
  const resolver = () => join(engine, 'package.json');
  try {
    // An engine without its host binary is not an engine.
    assert.equal(hostCommand(bin, resolver), undefined);
    await writeFile(join(engine, 'bin/nestlet-host'), '#!/bin/sh\n');
    await chmod(join(engine, 'bin/nestlet-host'), 0o755);
    assert.deepEqual(hostCommand(`:${bin}`, resolver), {
      command: join(engine, 'bin/nestlet-host'),
      args: ['--engine', engine],
    });
    assert.equal(hostCommand(bin, missing), undefined);
    await writeFile(join(bin, 'nestlet-host'), '#!/bin/sh\n');
    // A non-executable file on PATH is not a host.
    assert.equal(hostCommand(bin, resolver)?.args[0], '--engine');
    await chmod(join(bin, 'nestlet-host'), 0o755);
    assert.deepEqual(hostCommand(bin, resolver), { command: 'nestlet-host', args: [] });
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

await test('the standard socket is used when it answers, else a missing host names `nestlet setup`', async () => {
  const saved = { PATH: process.env.PATH, XDG_RUNTIME_DIR: process.env.XDG_RUNTIME_DIR };
  const runtime = await mkdtemp(join(tmpdir(), 'nestlet-test-'));
  const standard = join(runtime, 'nestlet/host.sock');
  const server = new Server();
  process.env.XDG_RUNTIME_DIR = runtime;
  process.env.PATH = runtime; // no nestlet-host here
  try {
    const signal = new AbortController().signal;
    await assert.rejects(
      hostConnector()(signal),
      (error) => error instanceof HostSetupError && /nestlet setup/.test(error.message),
    );
    await mkdir(join(runtime, 'nestlet'));
    await new Promise((resolve, reject) =>
      server.bindAsync(`unix:${standard}`, ServerCredentials.createInsecure(), (error) =>
        error ? reject(error) : resolve(),
      ),
    );
    const connection = await hostConnector()(signal);
    assert.equal(connection.socketPath, standard);
    await connection.close();
    const explicit = await hostConnector({ socketPath: standard })(signal);
    assert.equal(explicit.socketPath, standard);
    await explicit.close();
  } finally {
    restore(saved);
    server.forceShutdown();
    await rm(runtime, { recursive: true, force: true });
  }
});
