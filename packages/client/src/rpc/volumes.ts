import { Machines } from '../generated/machines_pb';
import { toVolume } from '../facade/machines_wire';
import type { MachinesApi } from './connection';
import { shortMs, type Call } from './call';

// mkfs of a large sparse disk takes seconds.
const volumeMs = 60_000;

export function volumeApi(
  call: Call,
): Pick<MachinesApi, 'createVolume' | 'openVolume' | 'removeVolume'> {
  const { method } = Machines;
  return {
    async createVolume(name, sizeBytes, signal) {
      return toVolume(await call(method.createVolume, { name, sizeBytes }, signal, volumeMs));
    },
    async openVolume(ref, signal) {
      return toVolume(await call(method.openVolume, ref, signal, shortMs));
    },
    async removeVolume(ref, signal) {
      return toVolume(await call(method.removeVolume, ref, signal, volumeMs));
    },
  };
}
