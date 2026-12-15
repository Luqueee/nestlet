import { randomUUID } from 'node:crypto';
import type {
  ForkOptions,
  HostCapabilities,
  Machine,
  RestoreReport,
  Snapshot,
  SnapshotOptions,
} from '../model.js';
import type { MachineReply } from '../rpc/connection.js';
import { networkPlan, positive } from './builder.js';
import {
  InvalidReferenceError,
  MachineConfigError,
  MachineError,
  failedPrecondition,
  replayed,
} from './errors.js';
import { mebibytes } from './size.js';
import { machineFiles } from './files.js';
import { machineHandle, type Transport } from './machine.js';

// Zero inherits the source's value on the host.
function memoryRequest({ memory, memoryMiB }: ForkOptions): number {
  if (memory === undefined) return memoryMiB === undefined ? 0 : positive('memoryMiB', memoryMiB);
  if (memoryMiB !== undefined)
    throw new MachineConfigError('memory', 'cannot be combined with memoryMiB');
  return mebibytes('memory', memory);
}

function request(source: string, options: ForkOptions) {
  const { name, cpus, network } = options;
  if (name !== undefined && (typeof name !== 'string' || !name))
    throw new MachineConfigError('name', 'must be a non-empty string when given');
  return {
    requestId: randomUUID(),
    source,
    ...(name === undefined ? {} : { name }),
    // Zero inherits the source's value on the host.
    cpus: cpus === undefined ? 0 : positive('cpus', cpus),
    memoryMiB: memoryRequest(options),
    ...(network === undefined ? {} : { bridge: networkPlan(network).bridge }),
  };
}

export function sourceId(source: Machine | string): string {
  const id = typeof source === 'string' ? source : source?.id;
  if (typeof id !== 'string' || !id || (typeof source !== 'string' && !source.fork))
    throw new InvalidReferenceError('source', 'must be a Machine or a machine ID or name');
  return id;
}

/**
 * Wraps host replies in handles the client owns, so closing it destroys them, and forks a machine
 * of this client or the one the host knows by ID or name.
 */
export function owned(
  transport: Transport,
  negotiate: () => Promise<HostCapabilities>,
  live: Set<Machine>,
  snapshot: (source: Machine, name: string, options?: SnapshotOptions) => Promise<Snapshot>,
) {
  const adopt = (reply: MachineReply, restored?: RestoreReport): Machine => {
    const machine = machineHandle(
      transport,
      { ...reply, ...(restored ? { restored } : {}) },
      (done) => live.delete(done),
      {
        fork,
        snapshot,
        files: (machineId) => machineFiles(transport, machineId, negotiate),
        leaseMs: async () => (await negotiate()).machineLeaseMs,
      },
    );
    live.add(machine);
    return machine;
  };
  async function fork(source: Machine | string, options: ForkOptions = {}): Promise<Machine> {
    const wire = request(sourceId(source), options);
    // A machine this client stopped or destroyed is no source; the host would refuse it too.
    if (typeof source !== 'string' && source.state !== 'running')
      throw new MachineError('fork', failedPrecondition);
    if (!(await negotiate()).liveDiskCapture) throw new MachineError('fork', failedPrecondition);
    return adopt(
      await replayed('fork', async () => (await transport.machines()).fork(wire, transport.signal)),
    );
  }
  return { adopt, fork };
}
