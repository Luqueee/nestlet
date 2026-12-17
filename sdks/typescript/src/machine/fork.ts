import type { HostCapabilities, Machine, RestoreReport } from '../model/core';
import type { machineOperations } from '../facade/machines_ops';
import type { MachineReply } from '../facade/machine';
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
  options: {
    operations: Pick<ReturnType<typeof machineOperations>, 'fork' | 'snapshot' | 'commitMachine'>;
    lifecycle: { adopted(): void; released(): Promise<void> } | undefined;
  },
) {
  const adopt = (reply: MachineReply, restored?: RestoreReport, lease = false): Machine => {
    const machine = machineHandle(
      transport,
      { ...reply, ...(restored ? { restored } : {}) },
      (done) => {
        live.delete(done);
        return live.size === 0 ? options.lifecycle?.released() : undefined;
      },
      {
        fork: options.operations.fork,
        snapshot: options.operations.snapshot,
        commit: options.operations.commitMachine,
        negotiate,
        lease,
      },
    );
    live.add(machine);
    options.lifecycle?.adopted();
    return machine;
  };
  return { adopt };
}
