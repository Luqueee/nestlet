/** Host-side system disk store and machine limits. Every path is absolute. */
export interface SystemOptions {
  readonly store: string;
  readonly firmware: { readonly code: string; readonly varsTemplate: string };
  /** Host bridges machines may attach to. */
  readonly bridges?: readonly string[];
  /** What a DHCP or empty-bridge request attaches to; must be one of `bridges`. */
  readonly defaultBridge?: string;
  /** Offer user-mode NAT to machines; only where the backend provides it. */
  readonly nat?: boolean;
  readonly maxMachines?: number;
  /** Largest single volume in bytes; the host's own limit when absent. */
  readonly maxVolumeBytes?: number;
  /** Sum of all volume sizes in bytes; the host's own limit when absent. */
  readonly volumeQuotaBytes?: number;
  /** Largest image archive in bytes; the host's own limit when absent. */
  readonly maxArchiveBytes?: number;
  /**
   * Registries `pullImage` may contact; none (or absent) disables pulling. The host reads any
   * credential from `passwordFile` itself: the SDK never sees, sends or returns one.
   */
  readonly registries?: readonly RegistryPolicy[];
  /** Enables image builds in an isolated build VM; absent means `buildImage` is unsupported. */
  readonly build?: BuildHostOptions;
}

/** The build VM and what a build may use. */
export interface BuildHostOptions {
  /** Id of the sealed system disk that holds BuildKit (see `build-builder.sh`). */
  readonly diskId: string;
  /** Networks builds may ask for; each must also be in `bridges`. */
  readonly networks?: readonly string[];
  readonly cacheBytes?: number;
  readonly maxContextBytes?: number;
  readonly outputBytes?: number;
  readonly cpus?: number;
  readonly memoryMib?: number;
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
