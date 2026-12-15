import type { ByteSize, HostCapabilities, Volume } from '../model.js';
import { MachineConfigError, MachineError, failedPrecondition, mapped } from './errors.js';
import type { MachineMountRequest, MachinesApi, Reference } from '../rpc/connection.js';
import { reference } from './references.js';
import { parseSize } from './size.js';
import type { Transport } from './machine.js';

const nameShape = /^[A-Za-z0-9_][A-Za-z0-9_.-]{0,63}$/;
const pathShape = /^\/[A-Za-z0-9_./-]+$/;
const maxPath = 255;
const u64 = 0xffff_ffff_ffff_ffffn;

const nameRule = '1-64 of [A-Za-z0-9_.-], not starting with a dot';
const validName = (value: unknown): value is string =>
  typeof value === 'string' && nameShape.test(value);

/** A volume handle (exact generation) or a volume name (whatever the host calls it now). */
export function volumeRef(field: string, value: unknown): Reference {
  return reference(field, 'volume', value, validName);
}

function volumeName(field: string, value: unknown): string {
  if (!validName(value)) throw new MachineConfigError(field, `must be ${nameRule}`);
  return value;
}

function volumeSize(value: ByteSize): bigint {
  const size = parseSize('sizeBytes', value);
  if (size > u64) throw new MachineConfigError('sizeBytes', 'must fit in 64 bits');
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
  existing: readonly MachineMountRequest[],
  volume: unknown,
  path: unknown,
): readonly MachineMountRequest[] {
  const { name, id } = volumeRef('mount', volume);
  const mount = { volume: name, volumeId: id, path: mountPath(path) };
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
    createVolume: async (name: string, sizeBytes: ByteSize): Promise<Volume> => {
      const wire = volumeName('name', name);
      const size = volumeSize(sizeBytes);
      return run('createVolume', (api) => api.createVolume(wire, size, transport.signal));
    },
    openVolume: async (volume: Volume | string): Promise<Volume> => {
      const wire = volumeRef('name', volume);
      return run('openVolume', (api) => api.openVolume(wire, transport.signal));
    },
    removeVolume: async (volume: Volume | string): Promise<Volume> => {
      const wire = volumeRef('volume', volume);
      return run('removeVolume', (api) => api.removeVolume(wire, transport.signal));
    },
  };
}
