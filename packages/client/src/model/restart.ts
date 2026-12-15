export interface LeaseCapabilities {
  /** How long the host keeps a machine its owner stopped renewing; the SDK renews. Zero when unstated. */
  readonly machineLeaseMs: number;
}

export interface RestartOptions {
  /** Bounds the boot; absent selects the host default. */
  readonly startTimeoutMs?: number;
  /** Aborting rejects the call; the host may still finish the boot. */
  readonly signal?: AbortSignal;
}

export interface Restartable {
  /**
   * Cold boots this stopped machine again from the disks it kept: same id and name, `state` is
   * `running`; memory and processes are gone. Rejects with `restart-unsupported` when the machine
   * had a network or a volume. A failed boot leaves it stopped, so it can be retried.
   */
  restart(options?: RestartOptions): Promise<void>;
}
