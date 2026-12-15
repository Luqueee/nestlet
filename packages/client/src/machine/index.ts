import type { HostCapabilities, Machine, MachineClient } from '../model/core';
import type { HostConnection, MachinesApi } from '../rpc/connection';
import { builder } from './builder';
import { owned } from './fork';
import { MachineConfigError, MachineError, failedPrecondition, mapped } from './errors';
import { imageBinding, imageOps } from './images';
import { restorer, snapshotOps } from './snapshot';
import { volumeOps } from './volume';

export {
  InvalidReferenceError,
  MachineConfigError,
  MachineError,
  UnsupportedHostError,
} from './errors';
export type { MachineFailureKind } from './errors';
export { Network } from './network';

/** The host's capabilities, asked once; a failure is not remembered. */
function memoizedNegotiate(machines: () => Promise<MachinesApi>, closing: AbortSignal) {
  let negotiated: Promise<HostCapabilities> | undefined;
  return () =>
    (negotiated ??= mapped('negotiate', async () => (await machines()).negotiate(closing)).catch(
      (error: unknown) => {
        negotiated = undefined;
        throw error;
      },
    ));
}

async function withDisks(negotiate: () => Promise<HostCapabilities>, operation: string) {
  const capabilities = await negotiate();
  if (!capabilities.systemDisks) throw new MachineError(operation, failedPrecondition);
  return capabilities;
}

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
  const negotiate = memoizedNegotiate(machines, closing);
  const disks = (operation: string) => withDisks(negotiate, operation);
  const { bound } = imageBinding(negotiate);
  const snapshots = snapshotOps(transport, negotiate);
  const { adopt, fork, commitMachine } = owned(transport, negotiate, live, snapshots.snapshot);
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
      commitMachine,
      ...volumeOps(transport, negotiate),
      ...imageOps(transport, negotiate),
      restore: restorer(transport, negotiate, adopt),
      builder(name) {
        if (name !== undefined && (typeof name !== 'string' || !name))
          throw new MachineConfigError('name', 'must be a non-empty string when given');
        const context = {
          transport,
          ready: () => disks('start'),
          adopt,
          bind: bound,
        };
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
