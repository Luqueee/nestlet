import { InvalidReferenceError, MachineConfigError } from './errors';

/** A handle of this kind selects its exact generation (name and id); a string, whatever the host calls the name. */
export function namedRef(
  kind: 'volume' | 'snapshot',
  field: string,
  value: { readonly kind: typeof kind; readonly name: string; readonly id: string } | string,
): { name: string; id: string } {
  const named = typeof value === 'string' ? { name: value, id: '' } : value;
  if (named?.name && (typeof value === 'string' || (value.kind === kind && value.id)))
    return { name: named.name, id: named.id };
  throw new InvalidReferenceError(
    field,
    `must be a ${kind === 'volume' ? 'Volume' : 'Snapshot'} or its name`,
  );
}

/** A 32-bit unsigned integer, or 0 (the host's default) when absent. */
export function u32(field: string, value: number | undefined): number {
  if (value === undefined) return 0;
  if (!Number.isInteger(value) || value < 0 || value > 0xffff_ffff)
    throw new MachineConfigError(field, 'must be a 32-bit unsigned integer');
  return value;
}

/** A required non-empty string. */
export function nonEmpty(field: string, value: unknown): string {
  if (typeof value !== 'string' || !value)
    throw new MachineConfigError(field, 'must be a non-empty string');
  return value;
}

/** An optional string; the host decides what an empty one means. */
export function optionalString(field: string, value: string | undefined): string {
  if (value === undefined) return '';
  if (typeof value !== 'string') throw new MachineConfigError(field, 'must be a string');
  return value;
}
