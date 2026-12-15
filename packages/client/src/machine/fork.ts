import type { HostCapabilities, Machine, RestoreReport } from '../model/core';
import type { machineOperations } from '../facade/machines_ops';
import type { MachineReply } from '../facade/machine';
import { machineFiles } from './files';
import { machineHandle } from './machine';
import type { Transport } from './transport';

/**
 * Wraps host replies in handles the client owns, so closing it destroys them, and forks a machine
 * of this client or the one the host knows by ID or name.
 */
export function owned(
  transport: Transport,
  negotiate: () => Promise<HostCapabilities>,
  live: Set<Machine>,
  operations: Pick<ReturnType<typeof machineOperations>, 'fork' | 'snapshot' | 'commitMachine'>,
) {
  const adopt = (reply: MachineReply, restored?: RestoreReport): Machine => {
    const machine = machineHandle(
      transport,
      { ...reply, ...(restored ? { restored } : {}) },
      (done) => live.delete(done),
      {
        fork: operations.fork,
        snapshot: operations.snapshot,
        commit: operations.commitMachine,
        files: (machineId) => machineFiles(transport, machineId, negotiate),
        leaseMs: async () => (await negotiate()).machineLeaseMs,
      },
    );
    live.add(machine);
    return machine;
  };
  return { adopt };
}
