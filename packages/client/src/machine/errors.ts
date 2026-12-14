import { HostRpcError } from '../rpc/connection.js';

/** The caller's input is invalid. Thrown before any request is sent. */
export class MachineConfigError extends Error {
  constructor(
    readonly field: string,
    reason: string,
  ) {
    super(`Invalid machine ${field}: ${reason}`);
  }
}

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
  | 'internal';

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
 * The host refused or failed a machine operation. The host's own diagnostic is never exposed.
 * `property` names the host property that changed when `kind` is `incompatible-snapshot`.
 */
export class MachineError extends Error {
  readonly kind: MachineFailureKind;
  readonly property?: string;
  constructor(
    readonly operation: string,
    readonly code: number,
    property?: string,
  ) {
    const kind = property === undefined ? (kinds.get(code) ?? 'internal') : 'incompatible-snapshot';
    super(`Machine ${operation} failed: ${kind} (gRPC ${code})`);
    this.kind = kind;
    if (property !== undefined) this.property = property;
  }
}

// The only host text that is interpreted, and only the captured property name leaves.
const incompatible = /^incompatible snapshot: ([a-z0-9-]+)$/;

const unimplemented = 12;

/** gRPC FAILED_PRECONDITION. */
export const failedPrecondition = 9;

/** Runs one machines RPC and gives its failures their typed form. */
export async function mapped<T>(operation: string, run: () => Promise<T>): Promise<T> {
  try {
    return await run();
  } catch (error) {
    if (!(error instanceof HostRpcError)) throw error;
    if (error.code === unimplemented) throw new UnsupportedHostError();
    const property =
      operation === 'restore' && error.code === failedPrecondition
        ? incompatible.exec(error.detail)?.[1]
        : undefined;
    throw new MachineError(operation, error.code, property);
  }
}

/** Runs `send` once more after a lost connection; the same request id makes the retry a replay. */
export async function replayed<T>(operation: string, send: () => Promise<T>): Promise<T> {
  const attempt = () => mapped(operation, send);
  return attempt().catch((error: unknown) => {
    if (error instanceof MachineError && error.kind === 'unavailable') return attempt();
    throw error;
  });
}
