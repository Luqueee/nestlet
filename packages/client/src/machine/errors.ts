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
  | 'unsupported-with-volumes'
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
  | 'commit-failed'
  | 'internal';

/** What a recognized FAILED_PRECONDITION text adds to the plain gRPC class. */
type Refusal =
  | 'volume-in-use'
  | 'network-unavailable'
  | 'network-timeout'
  | 'address-in-use'
  | 'bridge-not-approved'
  | 'unsupported-with-volumes'
  | 'unsupported-for-image-machines'
  | 'restart-unsupported'
  | 'image-in-use'
  | 'image-verification-failed'
  | 'registry-not-permitted'
  | 'registry-denied'
  | 'image-not-found-in-registry'
  | 'file-not-found'
  | 'path-escape'
  | 'file-too-large'
  | 'unsupported-capability'
  | 'build-failed'
  | 'commit-failed';
type Refinement =
  | { readonly kind: 'incompatible-snapshot'; readonly property: string }
  | { readonly kind: Refusal };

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
 * For `network-timeout`, `detail` is the guest's reason after "network not configured:", such as
 * `duplicate address`, bounded and with control characters replaced.
 * `property` names the host property that changed when `kind` is `incompatible-snapshot`.
 */
export class MachineError extends Error {
  readonly kind: MachineFailureKind;
  readonly property?: string;
  readonly detail?: string;
  constructor(
    readonly operation: string,
    readonly code: number,
    refined?: Refinement,
    detail?: string,
  ) {
    const kind = refined?.kind ?? kinds.get(code) ?? 'internal';
    super(`Machine ${operation} failed: ${kind} (gRPC ${code})`);
    this.kind = kind;
    if (refined && 'property' in refined) this.property = refined.property;
    if (detail !== undefined) this.detail = detail;
  }
}

// The only host text that is interpreted, and only the captured property name leaves.
const incompatible = /^incompatible snapshot: ([a-z0-9-]+)$/;
const inUse = /^volume in use\b/;
const networkUnavailable =
  /^(no default bridge is configured|nat network is not available|cannot attach the network)/;
const networkNotConfigured = /^network not configured\b/;
const addressInUse = /^address already in use\b/;
const bridgeNotApproved = /^bridge is not approved/;
const unsupportedWithVolumes = /^unsupported with volumes\b/;
const unsupportedForImageMachines = /^unsupported for image machines\b/;
const restartRefused = /^a machine that had a network or a volume cannot restart/;
const imageInUse = /^image in use\b/;
const verificationFailed = /^image verification failed:/;
const notPermitted = /^this host does not permit/;
const fileNotFound = /^file not found\b/;
const buildUnsupported = /^unsupported capability: build/;
const commitUnsupported = /^unsupported capability: commit/;

const maxDetail = 64 * 1024;
const aborted = 10;
const deadlineExceeded = 4;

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

const invalidArgument = 3;
const notFound = 5;
/** gRPC PERMISSION_DENIED. */
export const permissionDenied = 7;

/** Runs one machines RPC and gives its failures their typed form. */
export async function mapped<T>(operation: string, run: () => Promise<T>): Promise<T> {
  try {
    return await run();
  } catch (error) {
    if (!(error instanceof HostRpcError)) throw error;
    if (error.code === unimplemented) throw new UnsupportedHostError();
    const refined = refine(operation, error);
    const detail =
      operation === 'buildImage' || operation === 'commitMachine'
        ? diagnostics(error.detail)
        : refined?.kind === 'network-timeout'
          ? diagnostics(error.detail.replace(/^network not configured:?\s*/, ''))
          : undefined;
    throw new MachineError(operation, error.code, refined, detail);
  }
}

// The operations whose refusal text, with its gRPC code, names a more specific kind.
const refusals: readonly (readonly [string, number, RegExp, Refusal])[] = [
  ['start', failedPrecondition, inUse, 'volume-in-use'],
  ['start', failedPrecondition, unsupportedForImageMachines, 'unsupported-for-image-machines'],
  ['start', failedPrecondition, networkUnavailable, 'network-unavailable'],
  ['fork', failedPrecondition, networkUnavailable, 'network-unavailable'],
  ['start', deadlineExceeded, networkNotConfigured, 'network-timeout'],
  ['fork', deadlineExceeded, networkNotConfigured, 'network-timeout'],
  ['start', failedPrecondition, addressInUse, 'address-in-use'],
  ['fork', failedPrecondition, addressInUse, 'address-in-use'],
  ['start', invalidArgument, bridgeNotApproved, 'bridge-not-approved'],
  ['fork', invalidArgument, bridgeNotApproved, 'bridge-not-approved'],
  ['removeVolume', failedPrecondition, inUse, 'volume-in-use'],
  ['snapshot', failedPrecondition, unsupportedWithVolumes, 'unsupported-with-volumes'],
  ['fork', failedPrecondition, unsupportedWithVolumes, 'unsupported-with-volumes'],
  ['seal', failedPrecondition, unsupportedForImageMachines, 'unsupported-for-image-machines'],
  ['fork', failedPrecondition, unsupportedForImageMachines, 'unsupported-for-image-machines'],
  ['snapshot', failedPrecondition, unsupportedForImageMachines, 'unsupported-for-image-machines'],
  ['restart', failedPrecondition, restartRefused, 'restart-unsupported'],
  ['removeImage', failedPrecondition, imageInUse, 'image-in-use'],
  ['loadImage', invalidArgument, verificationFailed, 'image-verification-failed'],
  ['pullImage', invalidArgument, verificationFailed, 'image-verification-failed'],
  ['pullImage', permissionDenied, notPermitted, 'registry-not-permitted'],
  ['pullImage', permissionDenied, /^/, 'registry-denied'],
  ['pullImage', notFound, /^/, 'image-not-found-in-registry'],
  ['readFile', notFound, fileNotFound, 'file-not-found'],
  ['writeFile', notFound, fileNotFound, 'file-not-found'],
  ['readFile', permissionDenied, /^/, 'path-escape'],
  ['writeFile', permissionDenied, /^/, 'path-escape'],
  ['readFile', resourceExhausted, /^/, 'file-too-large'],
  ['writeFile', resourceExhausted, /^/, 'file-too-large'],
  ['buildImage', failedPrecondition, buildUnsupported, 'unsupported-capability'],
  ['buildImage', aborted, /^/, 'build-failed'],
  ['commitMachine', failedPrecondition, commitUnsupported, 'unsupported-capability'],
  ['commitMachine', aborted, /^/, 'commit-failed'],
];

function refine(operation: string, error: HostRpcError): Refinement | undefined {
  if (operation === 'restore' && error.code === failedPrecondition) {
    const property = incompatible.exec(error.detail)?.[1];
    return property === undefined ? undefined : { kind: 'incompatible-snapshot', property };
  }
  const refusal = refusals.find(
    ([op, code, text]) => op === operation && code === error.code && text.test(error.detail),
  );
  return refusal && { kind: refusal[3] };
}

/** Runs `send` once more after a lost connection; the same request id makes the retry a replay. */
export async function replayed<T>(operation: string, send: () => Promise<T>): Promise<T> {
  const attempt = () => mapped(operation, send);
  return attempt().catch((error: unknown) => {
    if (error instanceof MachineError && error.kind === 'unavailable') return attempt();
    throw error;
  });
}
