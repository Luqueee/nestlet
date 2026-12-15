import type { HostCapabilities, Machine } from '../model/core';
import type { MachineClient } from '../model/client';
import type { HostConnection, MachinesApi } from '../rpc/connection';
import { owned } from './fork';
import { mapped } from './errors';
import { imageOps } from './images';
import { machineOperations } from '../facade/machines_ops';

export {
  InvalidReferenceError,
  MachineConfigError,
  MachineError,
  UnsupportedHostError,
} from './errors';
export type { MachineFailureKind } from './errors';
export { Network } from '../facade/network_planner';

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
  const operations = machineOperations(transport, negotiate, {
    adopt: (reply, report) => owner.adopt(reply, report),
  });
  const owner = owned(transport, negotiate, live, operations);
  return {
    client: {
      negotiate,
      ...operations,
      ...imageOps(transport, negotiate),
    },
    async close() {
      const results = await Promise.allSettled([...live].map((machine) => machine.destroy()));
      const errors: unknown[] = [];
      for (const result of results) if (result.status === 'rejected') errors.push(result.reason);
      if (errors.length) throw new AggregateError(errors, 'Machine cleanup failed');
    },
  };
}
