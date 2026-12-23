import { errorReasonKinds } from '../facade/errors_reasons';
import { HostRpcError } from '../rpc/connection';

/** The caller's input is invalid. Thrown before any request is sent. */
export class MachineConfigError extends Error {
  constructor(
    readonly field: string,
    reason: string,
  ) {
    super(`Invalid machine ${field}: ${reason}`);
  }
}

/**
 * A reference to an image, disk, machine, volume or snapshot has the wrong kind or is malformed.
 * Thrown before any request is sent.
 */
export class InvalidReferenceError extends MachineConfigError {}

/** The host runs without the `system` configuration and does not serve machines. */
export class UnsupportedHostError extends Error {
  constructor() {
    super('Nestlet host does not serve machines');
  }
}

export type MachineFailureKind =
  | 'invalid-argument'
  | 'not-found'
  | 'already-exists'
  | 'failed-precondition'
  | 'resource-exhausted'
  | 'deadline-exceeded'
  | 'unavailable'
  | 'incompatible-snapshot'
  | 'volume-in-use'
  | 'network-unavailable'
  | 'network-timeout'
  | 'address-in-use'
  | 'bridge-not-approved'
  | 'unsupported-for-image-machines'
  | 'restart-unsupported'
  | 'image-verification-failed'
  | 'image-in-use'
  | 'registry-not-permitted'
  | 'registry-denied'
  | 'image-not-found-in-registry'
  | 'file-not-found'
  | 'path-escape'
  | 'file-too-large'
  | 'unsupported-capability'
  | 'build-failed'
  | 'build-context-invalid'
  | 'commit-failed'
  | 'internal';

/** What the host's reason adds to the plain gRPC class of a failure. */
type Refinement = {
  readonly kind?: MachineFailureKind;
  readonly property?: string;
  readonly reason?: string;
  readonly metadata?: Readonly<Record<string, string>>;
};

// What a failure without a known reason is: the plain gRPC class, as an old host reports it.
const kinds = new Map<number, MachineFailureKind>([
  [3, 'invalid-argument'],
  [4, 'deadline-exceeded'],
  [5, 'not-found'],
  [6, 'already-exists'],
  [8, 'resource-exhausted'],
  [9, 'failed-precondition'],
  [14, 'unavailable'],
]);

/**
 * The host refused or failed a machine operation. The host's own diagnostic is never exposed,
 * except for `buildImage` and `commitMachine`, whose `detail` is the host's diagnostics: Dockerfile
 * line errors, the failing step or layer computation and its bounded output. That text is not sanitized and can contain secrets.
 * For `network-timeout`, `detail` is the guest's reason, such as
 * `duplicate address`, bounded and with control characters replaced.
 * `property` names the host property that changed when `kind` is `incompatible-snapshot`.
 * `reason` and `metadata` carry the host's structured ErrorInfo; metadata can include caller input.
 */
export class MachineError extends Error {
  readonly kind: MachineFailureKind;
  readonly property?: string;
  readonly detail?: string;
  readonly reason: string | undefined;
  readonly metadata: Readonly<Record<string, string>>;
  constructor(
    readonly operation: string,
    readonly code: number,
    refined?: Refinement,
    detail?: string,
  ) {
    const kind = refined?.kind ?? kinds.get(code) ?? 'internal';
    super(`Machine ${operation} failed: ${kind} (gRPC ${code})${missing(kind, refined)}`);
    this.kind = kind;
    this.reason = refined?.reason;
    this.metadata = refined?.metadata ?? {};
    if (refined?.property !== undefined) this.property = refined.property;
    if (detail !== undefined) this.detail = detail;
  }
}

/** Why a pull found no image; an old host does not name it. */
function missing(kind: MachineFailureKind, refined: Refinement | undefined): string {
  const image = refined?.metadata?.image;
  if (image === undefined) return '';
  if (kind === 'registry-denied')
    return `: ${image} does not exist or the host has no access to it`;
  return kind === 'image-not-found-in-registry' ? `: ${image} does not exist` : '';
}

// The kind of each reason the host reports, generated from the API description; an old host
// reports none, and an unknown reason is read as the plain gRPC class of its failure.
const reasonKinds: Readonly<Record<string, MachineFailureKind>> = errorReasonKinds;
const property = /^[a-z0-9-]+$/;

const maxDetail = 64 * 1024;

/** Host text for the caller, bounded, with control characters other than newline and tab replaced. */
function diagnostics(text: string): string {
  // eslint-disable-next-line no-control-regex
  return text.slice(0, maxDetail).replace(/[\u0000-\u0008\u000b-\u001f\u007f-\u009f]/g, '\ufffd');
}

const unimplemented = 12;

/** gRPC FAILED_PRECONDITION. */
export const failedPrecondition = 9;

/** gRPC RESOURCE_EXHAUSTED. */
export const resourceExhausted = 8;

/** Runs one machines RPC and gives its failures their typed form. */
export async function mapped<T>(operation: string, run: () => Promise<T>): Promise<T> {
  try {
    return await run();
  } catch (error) {
    if (!(error instanceof HostRpcError)) throw error;
    if (error.code === unimplemented) throw new UnsupportedHostError();
    const refined = refine(error);
    const detail =
      operation === 'buildImage' || operation === 'commitMachine'
        ? diagnostics(error.detail)
        : refined?.kind === 'network-timeout'
          ? diagnostics(error.detail)
          : undefined;
    throw new MachineError(
      operation,
      error.code,
      {
        ...refined,
        ...(error.reason === undefined ? {} : { reason: error.reason }),
        metadata: error.metadata,
      },
      detail,
    );
  }
}

function refine(error: HostRpcError): Refinement | undefined {
  const kind = error.reason === undefined ? undefined : reasonKinds[error.reason];
  if (kind === undefined) return undefined;
  const changed = error.metadata.property;
  return kind === 'incompatible-snapshot' && changed !== undefined && property.test(changed)
    ? { kind, property: changed }
    : { kind };
}

/** Runs `send` once more after a lost connection; the same request id makes the retry a replay. */
export async function replayed<T>(operation: string, send: () => Promise<T>): Promise<T> {
  const attempt = () => mapped(operation, send);
  return attempt().catch((error: unknown) => {
    if (error instanceof MachineError && error.kind === 'unavailable') return attempt();
    throw error;
  });
}
