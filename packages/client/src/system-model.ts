/** Host-side system disk store and machine limits. Every path is absolute. */
export interface SystemOptions {
  readonly store: string;
  readonly firmware: { readonly code: string; readonly varsTemplate: string };
  /** Host bridges machines may attach to. */
  readonly bridges?: readonly string[];
  readonly maxMachines?: number;
  /**
   * Registries `pullImage` may contact; none (or absent) disables pulling. The host reads any
   * credential from `passwordFile` itself: the SDK never sees, sends or returns one.
   */
  readonly registries?: readonly RegistryPolicy[];
}

/** One registry the host may pull from. Paths are absolute host paths. */
export interface RegistryPolicy {
  /** As references name it, e.g. `docker.io`. Unique. */
  readonly name: string;
  /** Absent derives it from `name`. */
  readonly endpoint?: string;
  readonly insecureHttp?: boolean;
  /** Extra CA bundle to trust for this registry. */
  readonly caFile?: string;
  /** Needs `passwordFile`. */
  readonly username?: string;
  /** Mode 0600 file holding the password; needs `username`. */
  readonly passwordFile?: string;
  /** Token services the host may send credentials to, besides the registry itself. */
  readonly tokenHosts?: readonly string[];
}
