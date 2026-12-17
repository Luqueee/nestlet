import type { ByteSize } from '../facade/machines';
import { parseSize } from '../facade/machines_size';
import type { HostCapabilities } from '../facade/capabilities';
import type { Volume } from '../facade/volume';
import { toVolume } from '../facade/volume_wire';
import { MachinesService } from '../generated/machines_pb';
import { MachineConfigError, mapped } from './errors';
import { namedRef, nonEmpty } from './references';
import type { Transport } from './transport';

type Gate = (operation: string, capability: keyof HostCapabilities) => Promise<unknown>;

/** The durable volumes of the host; the host validates names and sizes. */
export function volumeOperations(t: Transport, gate: Gate) {
  const call = async (
    operation: string,
    send: (
      machines: Awaited<ReturnType<Transport['machines']>>,
    ) => Promise<Parameters<typeof toVolume>[0]>,
  ) => {
    await gate(operation, 'volumes');
    return mapped(operation, async () => toVolume(await send(await t.machines())));
  };
  return {
    /**
     * Creates an empty durable volume. ALREADY_EXISTS for a taken name, RESOURCE_EXHAUSTED when
     * the size is above the host's per-volume limit or the total quota.
     */
    async createVolume(name: string, sizeBytes: ByteSize): Promise<Volume> {
      nonEmpty('name', name);
      const size = parseSize('sizeBytes', sizeBytes);
      if (size > 0xffff_ffff_ffff_ffffn)
        throw new MachineConfigError('sizeBytes', 'must fit in 64 bits');
      return call('createVolume', (m) =>
        m.call(MachinesService.method.createVolume, { name, sizeBytes: size }, t.signal, 60000),
      );
    },
    /** Resolves a volume by name, optionally pinned to the id it was issued for. */
    async openVolume(volume: Volume | string): Promise<Volume> {
      const request = namedRef('volume', 'name', volume);
      return call('openVolume', (m) =>
        m.call(MachinesService.method.getVolume, request, t.signal, 5000),
      );
    },
    /** Deletes an unmounted volume and its data. FAILED_PRECONDITION "volume in use" while mounted. */
    async removeVolume(volume: Volume | string): Promise<Volume> {
      const request = namedRef('volume', 'volume', volume);
      return call('removeVolume', (m) =>
        m.call(MachinesService.method.deleteVolume, request, t.signal, 60000),
      );
    },
  };
}
