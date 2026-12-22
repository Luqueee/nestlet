import test from 'node:test';
import assert from 'node:assert/strict';
import { create, toBinary } from '@bufbuild/protobuf';
import { MachinesService } from '../../dist/generated/machines_pb.js';
import {
  embeddedMachines,
  importDisk,
  type NativeCall,
  type NativeRuntime,
} from '../../dist/rpc/embedded.js';
import { HostRpcError } from '../../dist/rpc/connection.js';
import type { MachinesApi } from '../../src/rpc/connection.ts';

function hasCall(value: unknown): value is Pick<MachinesApi, 'call'> {
  return (
    typeof value === 'object' &&
    value !== null &&
    'call' in value &&
    typeof value.call === 'function'
  );
}

function nativeMachines(runtime: NativeRuntime): Pick<MachinesApi, 'call'> {
  const machines: unknown = embeddedMachines(runtime);
  if (!hasCall(machines)) throw new Error('native transport has no unary call');
  return machines;
}

const terminal = (code: number, message = '') => ({
  status: { code, message: Buffer.from(message), details: Buffer.alloc(0) },
});

async function unexpectedImport(): Promise<NativeCall> {
  throw new Error('unexpected disk import');
}

await test('native unary calls decode protobuf and preserve RPC errors', async () => {
  const methods: string[] = [];
  let code = 0;
  const runtime: NativeRuntime = {
    async start(method, mode) {
      methods.push(`${method}:${mode}`);
      let first = true;
      return {
        async send() {},
        async finish() {},
        async receive() {
          if (code === 0 && first) {
            first = false;
            return { message: Buffer.alloc(0) };
          }
          return terminal(code, 'private diagnostic');
        },
        async cancel() {},
      };
    },
    importDisk: unexpectedImport,
    async close() {},
  };
  const machines = nativeMachines(runtime);
  const signal = new AbortController().signal;
  const result = await machines.call(MachinesService.method.listMachines, {}, signal, 5000);
  assert.deepEqual(result.machines, []);
  assert.deepEqual(methods, ['ListMachines:unary']);
  code = 5;
  await assert.rejects(
    machines.call(MachinesService.method.listMachines, {}, signal, 5000),
    (error) =>
      error instanceof HostRpcError &&
      error.code === 5 &&
      !error.message.includes('private diagnostic'),
  );
});

await test('native disk import returns the existing system disk model', async () => {
  const request: unknown[] = [];
  let first = true;
  const runtime: NativeRuntime = {
    async start() {
      throw new Error('ordinary RPC must not be used for import');
    },
    async importDisk(fd, id, role) {
      request.push(fd, id, role);
      return {
        async send() {
          throw new Error('import has no input stream');
        },
        async finish() {
          throw new Error('import has no input stream');
        },
        async receive() {
          if (!first) return terminal(0);
          first = false;
          return {
            message: Buffer.from(
              toBinary(
                MachinesService.method.getDisk.output,
                create(MachinesService.method.getDisk.output, { diskId: 'base', digest: 'digest' }),
              ),
            ),
          };
        },
        async cancel() {},
      };
    },
    async close() {},
  };
  const disk = await importDisk(
    runtime,
    { fd: 42, id: 'base', role: 'server' },
    new AbortController().signal,
  );
  assert.deepEqual(request, [42, 'base', 'server']);
  assert.equal(disk.id, 'base');
  assert.equal(disk.digest, 'digest');
  assert.equal(disk.kind, 'system-disk');
});

await test('unlimited and long deadlines do not overflow Node timers', async (t) => {
  const timers: number[] = [];
  const original = globalThis.setTimeout;
  t.mock.method(
    globalThis,
    'setTimeout',
    (callback: (...args: unknown[]) => void, delay?: number, ...args: unknown[]) => {
      timers.push(delay ?? 0);
      return original(callback, delay, ...args);
    },
  );
  for (const timeout of [Infinity, 2_147_483_648]) {
    let first = true;
    const runtime: NativeRuntime = {
      async start() {
        return {
          async send() {},
          async finish() {},
          async receive() {
            if (first) {
              first = false;
              return { message: Buffer.alloc(0) };
            }
            return terminal(0);
          },
          async cancel() {},
        };
      },
      importDisk: unexpectedImport,
      async close() {},
    };
    const result = await nativeMachines(runtime).call(
      MachinesService.method.listMachines,
      {},
      new AbortController().signal,
      timeout,
    );
    assert.deepEqual(result.machines, []);
  }
  assert.deepEqual(timers, [2_147_483_647]);
});

await test('aborting a pending native call cancels it and preserves the caller reason', async () => {
  let finishReceive:
    | ((value: { status: { code: number; message: Buffer; details: Buffer } }) => void)
    | undefined;
  let cancelled = 0;
  const call: NativeCall = {
    async send() {},
    async finish() {},
    receive: () =>
      new Promise((resolve) => {
        finishReceive = resolve;
      }),
    async cancel() {
      cancelled++;
      finishReceive?.(terminal(1));
    },
  };
  const runtime: NativeRuntime = {
    async start() {
      return call;
    },
    importDisk: unexpectedImport,
    async close() {},
  };
  const controller = new AbortController();
  const operation = nativeMachines(runtime).call(
    MachinesService.method.listMachines,
    {},
    controller.signal,
    5000,
  );
  await new Promise<void>((resolve) => setImmediate(resolve));
  const reason = new Error('caller stopped');
  controller.abort(reason);
  await assert.rejects(operation, (error) => error === reason);
  assert.ok(cancelled > 0);
});
