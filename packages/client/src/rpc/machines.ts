import { create, fromBinary, toBinary } from '@bufbuild/protobuf';
import type {
  DescMessage,
  DescMethodUnary,
  MessageInitShape,
  MessageShape,
} from '@bufbuild/protobuf';
import {
  MachineState,
  Machines,
  type ExecResultSchema,
  type Disk,
  type Machine as WireMachine,
} from '../generated/machines_pb.js';
import type { ExecOptions, ExecResult, MachineState as State, SystemDisk } from '../model.js';
import type { MachineReply, MachinesApi } from './connection.js';

export type Rpc = <Request, Response>(
  path: string,
  codec: { encode: (request: Request) => Buffer; decode: (bytes: Buffer) => Response },
  request: Request,
  options: { signal: AbortSignal; timeout?: number | undefined },
) => Promise<Response>;

const shortMs = 5_000;
// The host hashes the whole backing chain to resolve a disk, which takes seconds for a real image.
const openDiskMs = 120_000;
const startMs = 180_000;
const stopMs = 60_000;
// Two boots: one from the captured disk and one more after the identity is regenerated.
const forkMs = 400_000;
const sealMs = 300_000;
// The host's own default bound is unknown to the client; this only keeps the call from hanging.
const execDefaultMs = 600_000;
const graceMs = 30_000;

const states = new Map<MachineState, State>([
  [MachineState.RUNNING, 'running'],
  [MachineState.STOPPED, 'stopped'],
  [MachineState.DESTROYED, 'destroyed'],
  [MachineState.CLEANUP_FAILED, 'cleanup-failed'],
]);

function disk(value: Disk): SystemDisk {
  if (!value.diskId || !value.digest) throw new Error('Invalid Nestlet system disk');
  return Object.freeze({
    kind: 'system-disk',
    id: value.diskId,
    ...(value.parentId ? { parentId: value.parentId } : {}),
    digest: value.digest,
  });
}

function machine(value: WireMachine, id?: string): MachineReply {
  const state = states.get(value.state);
  if (!value.machineId || (id !== undefined && value.machineId !== id) || !state)
    throw new Error('Invalid Nestlet machine');
  return { id: value.machineId, state, ...(value.name ? { name: value.name } : {}) };
}

function unary<I extends DescMessage, O extends DescMessage>(
  rpc: Rpc,
  method: DescMethodUnary<I, O>,
  request: MessageInitShape<I>,
  options: { signal: AbortSignal; timeout: number },
): Promise<MessageShape<O>> {
  return rpc(
    `/${method.parent.typeName}/${method.name}`,
    {
      encode: (value: MessageInitShape<I>) =>
        Buffer.from(toBinary(method.input, create(method.input, value))),
      decode: (bytes) => fromBinary(method.output, bytes),
    },
    request,
    options,
  );
}

function networked<
  T extends { readonly name?: string; readonly memoryMiB: number; readonly bridge?: string },
>(request: T) {
  const { bridge, memoryMiB, ...rest } = request;
  return {
    ...rest,
    name: request.name ?? '',
    memoryMib: memoryMiB,
    ...(bridge === undefined ? {} : { network: { bridge } }),
  };
}

function execRequest(
  machineId: string,
  command: Parameters<MachinesApi['exec']>[1],
  options: ExecOptions,
) {
  return {
    machineId,
    argv: 'argv' in command ? [...command.argv] : [],
    shell: 'shell' in command ? command.shell : '',
    timeoutMs: options.timeoutMs ?? 0,
    maxOutputBytes: options.maxOutputBytes ?? 0,
  };
}

const ref = (machineId: string) => ({ machineId });

function execResult(reply: MessageShape<typeof ExecResultSchema>): ExecResult {
  const { outcome } = reply;
  if (outcome.case === undefined) throw new Error('Invalid Nestlet exec result');
  return {
    ...(outcome.case === 'code' ? { exitCode: outcome.value } : { signal: outcome.value }),
    stdout: reply.stdout,
    stderr: reply.stderr,
    stdoutTruncated: reply.stdoutTruncated,
    stderrTruncated: reply.stderrTruncated,
  };
}

export function machinesApi(rpc: Rpc): MachinesApi {
  const { method } = Machines;
  const call = <I extends DescMessage, O extends DescMessage>(
    m: DescMethodUnary<I, O>,
    request: MessageInitShape<I>,
    signal: AbortSignal,
    timeout: number,
  ) => unary(rpc, m, request, { signal, timeout });
  return {
    async negotiate(signal) {
      const reply = await call(method.negotiate, {}, signal, shortMs);
      return {
        systemDisks: reply.systemDisks,
        bridgeNetwork: reply.bridgeNetwork,
        bridges: [...reply.bridges],
        liveDiskCapture: reply.liveDiskCapture,
      };
    },
    async openDisk(id, signal) {
      return disk(await call(method.openDisk, { diskId: id }, signal, openDiskMs));
    },
    async start(request, signal) {
      return machine(await call(method.start, networked(request), signal, startMs));
    },
    async inspect(id, signal) {
      return machine(await call(method.inspect, ref(id), signal, shortMs), id);
    },
    async exec(id, command, options, signal) {
      const timeout = (options.timeoutMs || execDefaultMs) + graceMs;
      const request = execRequest(id, command, options);
      return execResult(await call(method.exec, request, signal, timeout));
    },
    async stop(id, signal) {
      return machine(await call(method.stop, ref(id), signal, stopMs), id);
    },
    async fork(request, signal) {
      return machine(await call(method.fork, networked(request), signal, forkMs));
    },
    async seal(id, diskId, signal) {
      return disk(await call(method.seal, { machineId: id, diskId }, signal, sealMs));
    },
    async destroy(id, signal) {
      return machine(await call(method.destroy, ref(id), signal, stopMs), id);
    },
  };
}
