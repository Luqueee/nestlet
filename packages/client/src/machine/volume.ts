import type { HostCapabilities, MachineMount, Volume } from '../model.js';
import { MachineConfigError, MachineError, failedPrecondition, mapped } from './errors.js';
import type { MachinesApi } from '../rpc/connection.js';
import type { Transport } from './machine.js';

const nameShape = /^[A-Za-z0-9_][A-Za-z0-9_.-]{0,63}$/;
const pathShape = /^\/[A-Za-z0-9_./-]+$/;
const maxPath = 255;
const u64 = 0xffff_ffff_ffff_ffffn;

function volumeName(field: string, value: unknown): string {
  if (typeof value !== 'string' || !nameShape.test(value))
    throw new MachineConfigError(field, 'must be 1-64 of [A-Za-z0-9_.-] and not start with a dot');
  return value;
}

/** A volume handle or a volume name, as the name the host knows it by. */
export function volumeRef(field: string, value: unknown): string {
  if (typeof value === 'object' && value !== null && 'kind' in value && value.kind === 'volume')
    return volumeName(field, 'name' in value ? value.name : undefined);
  if (typeof value === 'string') return volumeName(field, value);
  throw new MachineConfigError(field, 'must be a Volume or its name');
}

function volumeSize(value: unknown): bigint {
  const size = typeof value === 'number' && Number.isSafeInteger(value) ? BigInt(value) : value;
  if (typeof size !== 'bigint' || size < 1n || size > u64)
    throw new MachineConfigError('sizeBytes', 'must be a positive integer of at most 64 bits');
  return size;
}

function mountPath(value: unknown): string {
  const ok =
    typeof value === 'string' &&
    value.length <= maxPath &&
    pathShape.test(value) &&
    value
      .slice(1)
      .split('/')
      .every((part) => part !== '' && part !== '.' && part !== '..');
  if (!ok)
    throw new MachineConfigError(
      'mount',
      'path must be absolute and normalized, not "/", and use only [A-Za-z0-9_./-]',
    );
  return value;
}

/** Validates one more mount of a machine against those already given. */
export function addMount(
  existing: readonly MachineMount[],
  volume: unknown,
  path: unknown,
): readonly MachineMount[] {
  const mount = { volume: volumeRef('mount', volume), path: mountPath(path) };
  for (const other of existing)
    if (
      other.path === mount.path ||
      other.path.startsWith(`${mount.path}/`) ||
      mount.path.startsWith(`${other.path}/`)
    )
      throw new MachineConfigError('mount', 'paths must not be equal or nested');
  return [...existing, mount];
}

/** Volume operations. A volume is plain data; the host owns what it names. */
export function volumeOps(transport: Transport, negotiate: () => Promise<HostCapabilities>) {
  const run = async <T>(operation: string, send: (api: MachinesApi) => Promise<T>): Promise<T> => {
    if (!(await negotiate()).volumes) throw new MachineError(operation, failedPrecondition);
    return mapped(operation, async () => send(await transport.machines()));
  };
  return {
    createVolume: async (name: string, sizeBytes: number | bigint): Promise<Volume> => {
      const wire = volumeName('name', name);
      const size = volumeSize(sizeBytes);
      return run('createVolume', (api) => api.createVolume(wire, size, transport.signal));
    },
    openVolume: async (name: string): Promise<Volume> => {
      const wire = volumeName('name', name);
      return run('openVolume', (api) => api.openVolume(wire, transport.signal));
    },
    removeVolume: async (volume: Volume | string): Promise<Volume> => {
      const wire = volumeRef('volume', volume);
      return run('removeVolume', (api) => api.removeVolume(wire, transport.signal));
    },
  };
}
