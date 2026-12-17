// The shape of a fluent plan. Only what the host cannot see is checked here (the base is an Image of
// this host or a string); the host validates every step it receives.
import { InvalidReferenceError, MachineConfigError } from '../errors';
import { isImage } from '../../facade/machines_ops';

export type Step =
  | { readonly kind: 'run'; readonly command: string | readonly string[] }
  | { readonly kind: 'env'; readonly vars: Readonly<Record<string, string>> }
  | { readonly kind: 'workdir'; readonly path: string }
  | { readonly kind: 'copy'; readonly source: string; readonly destination: string };

/** The `FROM` reference: an image handle's digest, or a tag or digest string as given. */
export function fromReference(base: unknown, hostId: string): string {
  if (isImage(base)) {
    if (base.hostId !== hostId) throw new MachineConfigError('base', 'was issued by another host');
    return base.digest;
  }
  if (typeof base !== 'string' || !base)
    throw new InvalidReferenceError('base', 'must be an Image or a non-empty string');
  return base;
}
