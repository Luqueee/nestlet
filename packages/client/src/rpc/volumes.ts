import { Machines, type Mount, type Volume as WireVolume } from '../generated/machines_pb.js';
import type { MachineMount, Volume } from '../model.js';
import type { MachinesApi } from './connection.js';
import { shortMs, type Call } from './call.js';

// mkfs of a large sparse disk takes seconds.
const volumeMs = 60_000;

export function mounts(wire: readonly Mount[]): readonly MachineMount[] {
  return Object.freeze(wire.map((m) => Object.freeze({ volume: m.volume, path: m.path })));
}

function volume(value: WireVolume): Volume {
  if (!value.name || !value.id || !value.sizeBytes) throw new Error('Invalid Nestlet volume');
  return Object.freeze({
    kind: 'volume',
    name: value.name,
    id: value.id,
    sizeBytes: value.sizeBytes,
    mounted: value.mounted,
  });
}

export function volumeApi(
  call: Call,
): Pick<MachinesApi, 'createVolume' | 'openVolume' | 'removeVolume'> {
  const { method } = Machines;
  return {
    async createVolume(name, sizeBytes, signal) {
      return volume(await call(method.createVolume, { name, sizeBytes }, signal, volumeMs));
    },
    async openVolume(ref, signal) {
      return volume(await call(method.openVolume, ref, signal, shortMs));
    },
    async removeVolume(ref, signal) {
      return volume(await call(method.removeVolume, ref, signal, volumeMs));
    },
  };
}
