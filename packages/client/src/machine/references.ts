import type { Machine } from '../model/core';
import type { Reference } from '../rpc/connection';
import { InvalidReferenceError } from './errors';

/**
 * A handle selects its exact generation (name and id); a string selects whatever the host
 * currently calls that name. Anything else, or a malformed name, is refused before any request.
 */
export function reference(
  field: string,
  kind: 'volume' | 'snapshot',
  value: unknown,
  validName: (name: unknown) => name is string,
): Reference {
  const found = typeof value === 'string' ? { name: value, id: '' } : handle(kind, value);
  if (found && validName(found.name)) return { name: found.name, id: found.id };
  throw new InvalidReferenceError(
    field,
    `must be a ${kind === 'volume' ? 'Volume' : 'Snapshot'} or its name`,
  );
}

function handle(kind: string, value: unknown): { name: unknown; id: string } | undefined {
  if (typeof value !== 'object' || value === null || !('kind' in value) || value.kind !== kind)
    return undefined;
  const id: unknown = 'id' in value ? value.id : undefined;
  return typeof id === 'string' && id
    ? { name: 'name' in value ? value.name : undefined, id }
    : undefined;
}

export function sourceId(source: Machine | string): string {
  const id = typeof source === 'string' ? source : source?.id;
  if (typeof id !== 'string' || !id || (typeof source !== 'string' && !source.fork))
    throw new InvalidReferenceError('source', 'must be a Machine or a machine ID or name');
  return id;
}
