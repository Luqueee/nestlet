import type { Machine } from '../model/core';
import type { MachineClient } from '../model/client';
import type { HostConnection } from '../rpc/connection';
import { owned } from './fork';
import { openObserver } from './machine';
import { buildOps } from './build/index';
import { machineOperations, negotiator } from '../facade/machines_ops';

export {
  InvalidReferenceError,
  MachineConfigError,
  MachineError,
  UnsupportedHostError,
} from './errors';
export type { MachineFailureKind } from './errors';
export { Network } from '../facade/network_planner';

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
  const negotiate = negotiator(transport);
  // The upload is the build's own; the public client does not offer it.
  // eslint-disable-next-line typescript/unbound-method
  const { uploadBuild, ...operations } = machineOperations(transport, negotiate, {
    adopt: (reply, report) => owner.adopt(reply, report),
  });
  const owner = owned(transport, negotiate, live, operations);
  return {
    client: {
      negotiate,
      ...operations,
      open: (id) => openObserver(transport, id, negotiate),
      ...buildOps(transport, negotiate, uploadBuild),
    },
    async close() {
      const results = await Promise.allSettled([...live].map((machine) => machine.destroy()));
      const errors: unknown[] = [];
      for (const result of results) if (result.status === 'rejected') errors.push(result.reason);
      if (errors.length) throw new AggregateError(errors, 'Machine cleanup failed');
    },
  };
}
