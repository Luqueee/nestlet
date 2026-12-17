import { MachineConfigError } from './errors';
import type { ByteSize } from '../facade/machines';

const units = new Map<string, bigint>([
  ['B', 1n],
  ['KB', 1000n],
  ['MB', 1000n ** 2n],
  ['GB', 1000n ** 3n],
  ['TB', 1000n ** 4n],
  ['KiB', 1n << 10n],
  ['MiB', 1n << 20n],
  ['GiB', 1n << 30n],
  ['TiB', 1n << 40n],
]);
const shape = /^(\d+)(?:\.(\d+))?(B|KB|MB|GB|TB|KiB|MiB|GiB|TiB)?$/;

function invalid(field: string, reason: string): never {
  throw new MachineConfigError(field, reason);
}

/**
 * A size in bytes. A number or bigint is bytes; a string is a positive integer or decimal with an
 * optional case-sensitive unit: `B`, `KB MB GB TB` (powers of 1000) or `KiB MiB GiB TiB`
 * (powers of 1024). The result must be a whole number of bytes.
 */
export function parseSize(field: string, value: ByteSize): bigint {
  let bytes: bigint;
  if (typeof value === 'bigint') bytes = value;
  else if (typeof value === 'number') {
    if (!Number.isSafeInteger(value)) invalid(field, 'must be a whole number of bytes');
    bytes = BigInt(value);
  } else if (typeof value === 'string') bytes = fromString(field, value);
  else return invalid(field, 'must be a number, a bigint or a size string like "512MiB"');
  if (bytes < 1n) invalid(field, 'must be positive');
  return bytes;
}

function fromString(field: string, text: string): bigint {
  const match = shape.exec(text);
  if (!match) return invalid(field, 'must be a positive number with an optional unit like "2GB"');
  const [, whole = '', fraction = '', unit = 'B'] = match;
  const scaled = BigInt(whole + fraction) * (units.get(unit) ?? 1n);
  const divisor = 10n ** BigInt(fraction.length);
  if (scaled % divisor !== 0n) return invalid(field, 'must be a whole number of bytes');
  return scaled / divisor;
}
