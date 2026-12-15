import { randomUUID } from 'node:crypto';
import type {
  ForkOptions,
  HostCapabilities,
  Machine,
  RestoreReport,
  Snapshot,
  SnapshotOptions,
} from '../model/core';
import { commitOps } from './commit';
import { sourceId } from './references';
import type { MachineReply } from '../rpc/connection';
import { positive } from './builder';
import { networkPlan, requireNetwork } from './network';
import { MachineConfigError, MachineError, failedPrecondition, replayed } from './errors';
import { mebibytes } from './size';
import { machineFiles } from './files';
import { machineHandle, type Transport } from './machine';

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
    ...(network === undefined ? {} : { network: networkPlan(network) }),
  };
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
  const { commitMachine } = commitOps(transport, negotiate);
  const adopt = (reply: MachineReply, restored?: RestoreReport): Machine => {
    const machine = machineHandle(
      transport,
      { ...reply, ...(restored ? { restored } : {}) },
      (done) => live.delete(done),
      {
        fork,
        snapshot,
        commit: commitMachine,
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
    const capabilities = await negotiate();
    if (!capabilities.liveDiskCapture) throw new MachineError('fork', failedPrecondition);
    requireNetwork('fork', wire.network, capabilities);
    return adopt(
      await replayed('fork', async () => (await transport.machines()).fork(wire, transport.signal)),
    );
  }
  return { adopt, fork, commitMachine };
}
