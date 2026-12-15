import { MachineConfigError } from './errors';
import type { MachineMountRequest, Reference } from '../rpc/connection';
import { reference } from './references';

const nameShape = /^[A-Za-z0-9_][A-Za-z0-9_.-]{0,63}$/;
const pathShape = /^\/[A-Za-z0-9_./-]+$/;
const maxPath = 255;

const validName = (value: unknown): value is string =>
  typeof value === 'string' && nameShape.test(value);

/** A volume handle (exact generation) or a volume name (whatever the host calls it now). */
export function volumeRef(field: string, value: unknown): Reference {
  return reference(field, 'volume', value, validName);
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
