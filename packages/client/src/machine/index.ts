import type { HostCapabilities, Machine, MachineClient } from '../model.js';
import type { HostConnection } from '../rpc/connection.js';
import { builder } from './builder.js';
import { owned } from './fork.js';
import { MachineConfigError, MachineError, failedPrecondition, mapped } from './errors.js';
import { imageBinding, imageOps } from './images.js';
import { restorer, snapshotOps } from './snapshot.js';
import { volumeOps } from './volume.js';

export {
  InvalidReferenceError,
  MachineConfigError,
  MachineError,
  UnsupportedHostError,
} from './errors.js';
export type { MachineFailureKind } from './errors.js';
export { Network } from './network.js';

/**
 * Machine operations over the client's shared host connection, which `host` opens on first use.
 * `close` destroys the machines still live; the host destroys any that remain with the session.
 */
export function machineClient(
  host: () => Promise<HostConnection>,
  closing: AbortSignal,
): { readonly client: MachineClient; close(): Promise<void> } {
  const machines = async () => (await host()).machines;
  const transport = { machines, signal: closing };
  const live = new Set<Machine>();
  let negotiated: Promise<HostCapabilities> | undefined;
  const negotiate = () =>
    (negotiated ??= mapped('negotiate', async () => (await machines()).negotiate(closing)).catch(
      (error: unknown) => {
        negotiated = undefined;
        throw error;
      },
    ));
  const disks = async (operation: string) => {
    if (!(await negotiate()).systemDisks) throw new MachineError(operation, failedPrecondition);
  };
  const { bound } = imageBinding(negotiate);
  const snapshots = snapshotOps(transport, negotiate);
  const { adopt, fork } = owned(transport, negotiate, live, snapshots.snapshot);
  return {
    client: {
      negotiate,
      async openDisk(id) {
        if (typeof id !== 'string' || !id)
          throw new MachineConfigError('diskId', 'must be a non-empty string');
        await disks('openDisk');
        return mapped('openDisk', async () => (await machines()).openDisk(id, closing));
      },
      fork,
      ...snapshots,
      ...volumeOps(transport, negotiate),
      ...imageOps(transport, negotiate),
      restore: restorer(transport, negotiate, adopt),
      builder(name) {
        if (name !== undefined && (typeof name !== 'string' || !name))
          throw new MachineConfigError('name', 'must be a non-empty string when given');
        const context = { transport, ready: () => disks('start'), adopt, bind: bound };
        return builder(context, name === undefined ? {} : { name });
      },
    },
    async close() {
      const results = await Promise.allSettled([...live].map((machine) => machine.destroy()));
      const errors: unknown[] = [];
      for (const result of results) if (result.status === 'rejected') errors.push(result.reason);
      if (errors.length) throw new AggregateError(errors, 'Machine cleanup failed');
    },
  };
}
