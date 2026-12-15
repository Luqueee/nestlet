import { randomUUID } from 'node:crypto';
import type {
  HostCapabilities,
  Machine,
  RestoreOptions,
  RestoreReport,
  Snapshot,
  SnapshotOptions,
} from '../model.js';
import type { MachineReply, Reference } from '../rpc/connection.js';
import { reference } from './references.js';
import { positive } from './builder.js';
import {
  MachineConfigError,
  MachineError,
  failedPrecondition,
  mapped,
  replayed,
} from './errors.js';
import { sourceId } from './fork.js';
import type { Transport } from './machine.js';

function name(field: string, value: unknown): string {
  if (typeof value !== 'string' || !value)
    throw new MachineConfigError(field, 'must be a non-empty string');
  return value;
}

const validName = (value: unknown): value is string => typeof value === 'string' && value !== '';

/** A snapshot handle (exact generation) or a name (whatever the host calls it now). */
function snapshotRef(field: string, value: unknown): Reference {
  return reference(field, 'snapshot', value, validName);
}

/** Snapshot operations. A snapshot is plain data; the host owns what it names. */
export function snapshotOps(transport: Transport, negotiate: () => Promise<HostCapabilities>) {
  const api = () => transport.machines();
  const supported = async (operation: string) => {
    if (!(await negotiate()).memoryCheckpoint)
      throw new MachineError(operation, failedPrecondition);
  };
  return {
    snapshot: async (
      source: Machine | string,
      label: string,
      options: SnapshotOptions = {},
    ): Promise<Snapshot> => {
      const request = {
        requestId: randomUUID(),
        source: sourceId(source),
        name: name('name', label),
        // Zero selects the host default.
        timeoutMs: options.timeoutMs === undefined ? 0 : positive('timeoutMs', options.timeoutMs),
      };
      // A machine this client stopped or destroyed is no source; the host would refuse it too.
      if (typeof source !== 'string' && source.state !== 'running')
        throw new MachineError('snapshot', failedPrecondition);
      await supported('snapshot');
      return replayed('snapshot', async () => (await api()).snapshot(request, transport.signal));
    },
    openSnapshot: async (snapshot: Snapshot | string): Promise<Snapshot> => {
      const wire = snapshotRef('name', snapshot);
      return mapped('openSnapshot', async () => (await api()).openSnapshot(wire, transport.signal));
    },
    removeSnapshot: async (snapshot: Snapshot | string): Promise<Snapshot> => {
      const wire = snapshotRef('snapshot', snapshot);
      return mapped('removeSnapshot', async () =>
        (await api()).removeSnapshot(wire, transport.signal),
      );
    },
  };
}

/** Starts machines from snapshots; the client owns them like any other machine. */
export function restorer(
  transport: Transport,
  negotiate: () => Promise<HostCapabilities>,
  adopt: (reply: MachineReply, restored: RestoreReport) => Machine,
) {
  return async (snapshot: Snapshot | string, options: RestoreOptions = {}): Promise<Machine> => {
    const { name: snapshotName, id: snapshotId } = snapshotRef('snapshot', snapshot);
    const request = {
      requestId: randomUUID(),
      snapshot: snapshotName,
      snapshotId,
      ...(options.name === undefined ? {} : { name: name('name', options.name) }),
      // Zero selects the host default.
      startTimeoutMs:
        options.startTimeoutMs === undefined
          ? 0
          : positive('startTimeoutMs', options.startTimeoutMs),
    };
    if (!(await negotiate()).memoryCheckpoint)
      throw new MachineError('restore', failedPrecondition);
    const { machine, report } = await replayed('restore', async () =>
      (await transport.machines()).restore(request, transport.signal),
    );
    return adopt(machine, report);
  };
}
