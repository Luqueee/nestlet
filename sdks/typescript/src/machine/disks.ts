import type { HostCapabilities } from '../facade/capabilities';
import type { SystemDisk } from '../facade/system_disk';
import { toSystemDisk } from '../facade/system_disk_wire';
import { MachinesService } from '../generated/machines_pb';
import { mapped } from './errors';
import { nonEmpty } from './references';
import type { Transport } from './transport';

type Gate = (operation: string, capability: keyof HostCapabilities) => Promise<unknown>;

/** System disk generations in the host's store. */
export function diskOperations(t: Transport, gate: Gate) {
  return {
    /** Resolves a system disk generation in the host's store. */
    async openDisk(id: string): Promise<SystemDisk> {
      nonEmpty('diskId', id);
      const request = { diskId: id };
      await gate('openDisk', 'systemDisks');
      return mapped('openDisk', async () =>
        toSystemDisk(
          await (
            await t.machines()
          ).call(MachinesService.method.getDisk, request, t.signal, 120000),
        ),
      );
    },
  };
}
