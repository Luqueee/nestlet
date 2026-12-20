import type { VolumeCheckpointMode } from '../facade/volume';
import { VolumeCheckpointMode as WireVolumeCheckpointMode } from '../generated/volume_pb';
import type { ByteSize } from './options';
import { parseSize } from './size';
import type { Machine } from '../model/core';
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

/** A size in whole MiB, rounded up. */
export function mebibytes(field: string, value: ByteSize): number {
  const mib = (parseSize(field, value) + 1048575n) / 1048576n;
  if (mib > 0xffff_ffffn) throw new MachineConfigError(field, 'is too large');
  return Number(mib);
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

const text = (value: unknown): value is string => typeof value === 'string' && value !== '';

export function isImage(value: unknown): value is { hostId: string; digest: string } {
  return (
    typeof value === 'object' &&
    value !== null &&
    'kind' in value &&
    value.kind === 'image' &&
    'hostId' in value &&
    text(value.hostId) &&
    'digest' in value &&
    text(value.digest)
  );
}

/** The handle's host (empty for a string) and the reference to send, checked before any request. */
export function imageTarget(field: string, value: unknown): { hostId: string; reference: string } {
  if (text(value)) return { hostId: '', reference: value };
  if (isImage(value)) return { hostId: value.hostId, reference: value.digest };
  throw new InvalidReferenceError(field, 'must be an Image or a tag or digest string');
}

/** A machine handle that can be forked, or the ID or name the host knows it by. */
export function sourceId(source: Machine | string): string {
  const id = typeof source === 'string' ? source : source?.id;
  if (typeof id !== 'string' || !id || (typeof source !== 'string' && !source.fork))
    throw new InvalidReferenceError('source', 'must be a Machine or a machine ID or name');
  return id;
}

/** The wire value of a snapshot or fork volume mode; absent is UNSPECIFIED, which the host rejects when it matters. */
export function volumeMode(value: VolumeCheckpointMode | undefined): WireVolumeCheckpointMode {
  if (value === undefined) return WireVolumeCheckpointMode.UNSPECIFIED;
  if (value === 'shared') return WireVolumeCheckpointMode.SHARED;
  if (value === 'copy') return WireVolumeCheckpointMode.COPY;
  throw new MachineConfigError('volumeMode', "must be 'shared' or 'copy'");
}
