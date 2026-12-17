import { MachinesService } from '../generated/machines_pb';
import type { HostCapabilities } from '../facade/capabilities';
import type { MachineReply } from '../facade/machine';
import type { RestoreReport } from '../facade/snapshot';
import { toHostCapabilities } from '../facade/capabilities_wire';
import { MachineError, failedPrecondition, mapped } from './errors';
import type { Transport } from './transport';
import { volumeOperations } from './volumes';
import { snapshotOperations } from './snapshots';
import { imageOperations } from './images';
import { diskOperations } from './disks';
import { inventoryOperations } from './inventory';
import { buildOperations } from './build/upload';
import { startBuilder } from './start';
import type { Machine } from '../model/core';

/** Operations of the machines client, bound to one host connection. */
export function machineOperations(
  t: Transport,
  negotiate: () => Promise<HostCapabilities>,
  hooks: { adopt: (reply: MachineReply, report?: RestoreReport) => Machine },
) {
  const gate = async (
    operation: string,
    capability: keyof HostCapabilities,
    refusal?: { readonly kind: 'unsupported-capability' },
  ) => {
    const capabilities = await negotiate();
    if (!capabilities[capability]) throw new MachineError(operation, failedPrecondition, refusal);
    return capabilities;
  };
  return {
    ...volumeOperations(t, gate),
    ...snapshotOperations(t, gate, hooks),
    ...imageOperations(t, gate),
    ...diskOperations(t, gate),
    ...inventoryOperations(t, gate, hooks),
    ...buildOperations(t),
    ...startBuilder(t, gate, hooks),
  };
}

/** Asks the host once what it can do and keeps the answer; a failure is not kept. */
export function negotiator(t: Transport): () => Promise<HostCapabilities> {
  let negotiated: Promise<HostCapabilities> | undefined;
  return () =>
    (negotiated ??= mapped('negotiate', async () =>
      toHostCapabilities(
        await (
          await t.machines()
        ).call(MachinesService.method.negotiateCapabilities, {}, t.signal, 5000),
      ),
    ).catch((error: unknown) => {
      negotiated = undefined;
      throw error;
    }));
}
