import { randomUUID } from 'node:crypto';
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
  type Snapshot as WireSnapshot,
} from '../generated/machines_pb';
import type { MachineState as State, Snapshot, SystemDisk } from '../model/core';
import type { NetworkPlan } from '../model/network';
import type { ExecOptions, ExecResult } from '../model/exec';
import type { MachineReply, MachinesApi } from './connection';
import { capabilities } from './capabilities';
import { shortMs, type Call } from './call';
import { buildApi } from './build';
import { fileApi } from './files';
import { image, imageApi } from './images';
import { attachment, observedNetwork } from './network';
import type { Streams } from './streams';
import { mounts, volumeApi } from './volumes';

export type Rpc = <Request, Response>(
  path: string,
  codec: { encode: (request: Request) => Buffer; decode: (bytes: Buffer) => Response },
  request: Request,
  options: { signal: AbortSignal; timeout?: number | undefined },
) => Promise<Response>;

// The host hashes the whole backing chain to resolve a disk, which takes seconds for a real image.
const openDiskMs = 120_000;
const startMs = 180_000;
const stopMs = 60_000;
// Two boots: one from the captured disk and one more after the identity is regenerated.
const forkMs = 400_000;
const sealMs = 300_000;
const snapshotMs = 300_000;
// One boot of the restored machine, with room for loading its memory.
const restoreMs = 360_000;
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

function snapshot(value: WireSnapshot): Snapshot {
  if (!value.name || !value.id || !value.sourceMachineId || !value.containsMemory)
    throw new Error('Invalid Nestlet snapshot');
  return Object.freeze({
    kind: 'snapshot',
    name: value.name,
    id: value.id,
    sourceMachineId: value.sourceMachineId,
    ...(value.diskId ? { diskId: value.diskId } : {}),
    createdAt: new Date(Number(value.createdUnixMs)),
    cpus: value.cpus,
    memoryMiB: value.memoryMib,
    compatibility: Object.freeze(
      Object.fromEntries(value.compatibility.map((fact) => [fact.property, fact.value])),
    ),
    containsMemory: true,
  });
}

function machine(value: WireMachine, id?: string): MachineReply {
  const state = states.get(value.state);
  if (!value.machineId || (id !== undefined && value.machineId !== id) || !state)
    throw new Error('Invalid Nestlet machine');
  return {
    id: value.machineId,
    state,
    mounts: mounts(value.mounts),
    ...(value.name ? { name: value.name } : {}),
    ...(value.imageDigest ? { imageDigest: value.imageDigest } : {}),
    ...(value.network ? { network: observedNetwork(value.network) } : {}),
  };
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
  T extends { readonly name?: string; readonly memoryMiB: number; readonly network?: NetworkPlan },
>(request: T) {
  const { network, memoryMiB, ...rest } = request;
  return {
    ...rest,
    name: request.name ?? '',
    memoryMib: memoryMiB,
    ...attachment(network),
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

function snapshotApi(
  call: Call,
): Pick<MachinesApi, 'snapshot' | 'openSnapshot' | 'removeSnapshot' | 'restore'> {
  const { method } = Machines;
  return {
    async snapshot({ timeoutMs, ...request }, signal) {
      const timeout = Math.max(snapshotMs, timeoutMs + graceMs);
      return snapshot(await call(method.snapshot, { ...request, timeoutMs }, signal, timeout));
    },
    async openSnapshot(selector, signal) {
      return snapshot(await call(method.openSnapshot, selector, signal, shortMs));
    },
    async removeSnapshot(selector, signal) {
      return snapshot(await call(method.removeSnapshot, selector, signal, shortMs));
    },
    async restore({ name, ...request }, signal) {
      const timeout = Math.max(restoreMs, request.startTimeoutMs + graceMs);
      const wire = { ...request, name: name ?? '' };
      const reply = await call(method.restore, wire, signal, timeout);
      if (!reply.machine) throw new Error('Invalid Nestlet restore result');
      return {
        machine: machine(reply.machine),
        report: { clockRefreshed: reply.clockRefreshed, sharedIdentity: [...reply.sharedIdentity] },
      };
    },
  };
}

// The host copies the disk and computes the layer in the build VM.
const commitMs = 600_000;

function commitApi(call: Call): Pick<MachinesApi, 'commitMachine'> {
  return {
    async commitMachine(request, signal) {
      return image(await call(Machines.method.commitMachine, request, signal, commitMs));
    },
  };
}

function leaseApi(call: Call): Pick<MachinesApi, 'renew' | 'destroy'> {
  const { method } = Machines;
  return {
    async renew(id, signal) {
      return machine(await call(method.renew, ref(id), signal, shortMs), id);
    },
    async destroy(id, signal) {
      return machine(await call(method.destroy, ref(id), signal, stopMs), id);
    },
  };
}

export function machinesApi(rpc: Rpc, streams: Streams): MachinesApi {
  const { method } = Machines;
  const call = <I extends DescMessage, O extends DescMessage>(
    m: DescMethodUnary<I, O>,
    request: MessageInitShape<I>,
    signal: AbortSignal,
    timeout: number,
  ) => unary(rpc, m, request, { signal, timeout });
  return {
    negotiate: async (signal) => capabilities(await call(method.negotiate, {}, signal, shortMs)),
    async openDisk(id, signal) {
      return disk(await call(method.openDisk, { diskId: id }, signal, openDiskMs));
    },
    async start(request, signal) {
      const wire = { ...networked(request), mounts: request.mounts.map((m) => ({ ...m })) };
      return machine(await call(method.start, wire, signal, startMs));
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
    async restart(id, startTimeoutMs, signal) {
      const timeout = Math.max(startMs, startTimeoutMs + graceMs);
      const request = { machineId: id, startTimeoutMs, requestId: randomUUID() };
      return machine(await call(method.restart, request, signal, timeout), id);
    },
    async fork(request, signal) {
      return machine(await call(method.fork, networked(request), signal, forkMs));
    },
    ...snapshotApi(call),
    ...volumeApi(call),
    ...imageApi(call, streams),
    ...fileApi(streams),
    ...buildApi(streams),
    async seal(id, diskId, signal) {
      return disk(
        await call(method.seal, { machineId: id, diskId, requestId: randomUUID() }, signal, sealMs),
      );
    },
    ...leaseApi(call),
    ...commitApi(call),
  };
}
