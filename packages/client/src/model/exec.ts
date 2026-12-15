import type { ExecResult } from '../facade/machine';

export type { ExecResult };

export interface ExecOptions {
  /** Zero or absent selects the host default. */
  readonly timeoutMs?: number;
  /** Per stream; absent selects the host default. */
  readonly maxOutputBytes?: number;
}
