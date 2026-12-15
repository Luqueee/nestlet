export interface ExecOptions {
  /** Zero or absent selects the host default. */
  readonly timeoutMs?: number;
  /** Per stream; absent selects the host default. */
  readonly maxOutputBytes?: number;
}

export interface ExecResult {
  /** Exactly one of `exitCode` and `signal` is set. */
  readonly exitCode?: number;
  readonly signal?: number;
  readonly stdout: Uint8Array;
  readonly stderr: Uint8Array;
  readonly stdoutTruncated: boolean;
  readonly stderrTruncated: boolean;
}
