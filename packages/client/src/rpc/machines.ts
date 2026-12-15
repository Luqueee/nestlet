import { randomUUID } from 'node:crypto';
import { create, fromBinary, toBinary } from '@bufbuild/protobuf';
import type {
  DescMessage,
  DescMethodUnary,
  MessageInitShape,
  MessageShape,
} from '@bufbuild/protobuf';
import { Machines } from '../generated/machines_pb';
import { toHostCapabilities as capabilities } from '../facade/capabilities_wire';
import { toExecResult, toMachineReply } from '../facade/machine_wire';
import { toSystemDisk } from '../facade/system_disk_wire';
import type { NetworkPlan } from '../model/network';
import type { ExecOptions } from '../model/exec';
import type { MachinesApi } from './connection';
import { shortMs, type Call } from './call';
import { buildApi } from './build';
import { fileApi } from './files';
import { imageApi } from './images';
import { attachment } from './network';
import type { Streams } from './streams';

export type Rpc = <Request, Response>(
  path: string,
  codec: { encode: (request: Request) => Buffer; decode: (bytes: Buffer) => Response },
  request: Request,
  options: { signal: AbortSignal; timeout?: number | undefined },
) => Promise<Response>;

const startMs = 180_000;
const stopMs = 60_000;
// Two boots: one from the captured disk and one more after the identity is regenerated.
const forkMs = 400_000;
const sealMs = 300_000;
// The host's own default bound is unknown to the client; this only keeps the call from hanging.
const execDefaultMs = 600_000;
const graceMs = 30_000;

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

function leaseApi(call: Call): Pick<MachinesApi, 'renew' | 'destroy'> {
  const { method } = Machines;
  return {
    async renew(id, signal) {
      return toMachineReply(await call(method.renew, ref(id), signal, shortMs), id);
    },
    async destroy(id, signal) {
      return toMachineReply(await call(method.destroy, ref(id), signal, stopMs), id);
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
    call,
    negotiate: async (signal) => capabilities(await call(method.negotiate, {}, signal, shortMs)),
    async start(request, signal) {
      const wire = { ...networked(request), mounts: request.mounts.map((m) => ({ ...m })) };
      return toMachineReply(await call(method.start, wire, signal, startMs));
    },
    async inspect(id, signal) {
      return toMachineReply(await call(method.inspect, ref(id), signal, shortMs), id);
    },
    async exec(id, command, options, signal) {
      const timeout = (options.timeoutMs || execDefaultMs) + graceMs;
      const request = execRequest(id, command, options);
      return toExecResult(await call(method.exec, request, signal, timeout));
    },
    async stop(id, signal) {
      return toMachineReply(await call(method.stop, ref(id), signal, stopMs), id);
    },
    async restart(id, startTimeoutMs, signal) {
      const timeout = Math.max(startMs, startTimeoutMs + graceMs);
      const request = { machineId: id, startTimeoutMs, requestId: randomUUID() };
      return toMachineReply(await call(method.restart, request, signal, timeout), id);
    },
    async fork(request, signal) {
      return toMachineReply(await call(method.fork, networked(request), signal, forkMs));
    },
    ...imageApi(call, streams),
    ...fileApi(streams),
    ...buildApi(streams),
    async seal(id, diskId, signal) {
      return toSystemDisk(
        await call(method.seal, { machineId: id, diskId, requestId: randomUUID() }, signal, sealMs),
      );
    },
    ...leaseApi(call),
  };
}
