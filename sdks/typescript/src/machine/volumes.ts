import type { VolumeOptions } from './options';
import type { HostCapabilities } from '../facade/capabilities';
import type { Volume } from '../facade/volume';
import { toVolume } from '../facade/volume_wire';
import { MachinesService } from '../generated/machines_pb';
import { mapped } from './errors';
import { namedRef, nonEmpty, optionalString } from './references';
import type { Transport } from './transport';

type Gate = (operation: string, capability: keyof HostCapabilities) => Promise<unknown>;

/** The directory volumes of the host; the host validates names and paths. */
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
     * Registers a host directory under `name`, or creates a managed one when no `path` is given;
     * the returned volume reports the directory's path. ALREADY_EXISTS for a taken name; the host
     * rejects paths the caller cannot access.
     */
    async createVolume(name: string, options: VolumeOptions = {}): Promise<Volume> {
      nonEmpty('name', name);
      const path = options.path === undefined ? {} : { path: optionalString('path', options.path) };
      return call('createVolume', (m) =>
        m.call(MachinesService.method.createVolume, { name, ...path }, t.signal, 60000),
      );
    },
    /** Resolves a volume by name, optionally pinned to the id it was issued for. */
    async openVolume(volume: Volume | string): Promise<Volume> {
      const request = namedRef('volume', 'name', volume);
      return call('openVolume', (m) =>
        m.call(MachinesService.method.getVolume, request, t.signal, 5000),
      );
    },
    /** Removes the registration. The directory and its contents are never deleted. FAILED_PRECONDITION "volume in use" while mounted. */
    async removeVolume(volume: Volume | string): Promise<Volume> {
      const request = namedRef('volume', 'volume', volume);
      return call('removeVolume', (m) =>
        m.call(MachinesService.method.deleteVolume, request, t.signal, 60000),
      );
    },
  };
}
