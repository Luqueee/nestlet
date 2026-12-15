import type { BuildCapabilities, BuildClient } from './build';
import type { FileCapabilities, MachineFiles } from './files';
import type { LeaseCapabilities, Restartable } from './restart';
import type { MachineNetwork, NetworkInput } from './network';
import type { SystemOptions } from './system';
import type { ExecOptions, ExecResult } from './exec';
import type { CommitCapabilities, CommitClient, Committable } from './commit';
import type { ImageBoot, ImageBooted, ImageCapabilities, ImageClient } from './images';
export interface HostAssets {
  readonly kernel: string;
  readonly initramfs: string;
  readonly bootImage: string;
  readonly blankDisk: string;
  readonly cacheDir: string;
  readonly mkfsExt4?: string;
}

/** QEMU/KVM on Linux x64, or Virtualization.framework through a signed helper on macOS arm64. */
export type HostBackend =
  | { readonly kind: 'qemu'; readonly qemu?: string; readonly qemuImg?: string }
  | { readonly kind: 'vz'; readonly helper: string };

export type NestletClientOptions =
  | { readonly socketPath: string; readonly host?: never }
  | {
      readonly socketPath?: never;
      readonly host: {
        readonly executable: string;
        readonly assets: HostAssets;
        readonly backend: HostBackend;
        readonly images: Readonly<Record<string, string>>;
        /** Enables the machine API. Requires the `qemu` backend. */
        readonly system?: SystemOptions;
      };
    };

export interface WorkspaceOptions {
  readonly imageId: string;
  readonly argv: readonly string[];
  readonly guestTcpPort: number;
  readonly env?: Readonly<Record<string, string>>;
}

export type WorkspaceState =
  | 'starting'
  | 'running'
  | 'failed'
  | 'releasing'
  | 'released'
  | 'cleanup-failed';

/** Where the host says a workspace failed. The host's own diagnostic text is never exposed. */
export type WorkspaceFailure =
  | 'preparation'
  | 'workspace-start'
  | 'workload-start'
  | 'workload-exit'
  | 'observation-lost'
  | 'lease-expired'
  | 'cleanup';

export interface WorkspaceStatus {
  readonly state: WorkspaceState;
  readonly endpoint?: { readonly host: '127.0.0.1'; readonly port: number };
  readonly primaryFailure?: WorkspaceFailure;
  readonly cleanupFailure?: WorkspaceFailure;
}

export interface WorkspaceLease {
  readonly id: string;
  readonly status: WorkspaceStatus;
  readonly failed: Promise<never>;
  /** Waits for the forwarded endpoint, not for application readiness. */
  ready(options?: {
    readonly signal?: AbortSignal;
  }): Promise<{ readonly host: '127.0.0.1'; readonly port: number }>;
  release(): Promise<void>;
}

export interface NestletClient {
  /** Machines booted from system disks. Nothing connects until the first call. */
  readonly machines: MachineClient;
  acquire(
    workspace: WorkspaceOptions,
    options?: { readonly signal?: AbortSignal },
  ): Promise<WorkspaceLease>;
  close(): Promise<void>;
}

/** What the host reports it can do. */
export interface HostCapabilities
  extends
    ImageCapabilities,
    LeaseCapabilities,
    FileCapabilities,
    BuildCapabilities,
    CommitCapabilities {
  readonly systemDisks: boolean;
  readonly bridgeNetwork: boolean;
  readonly bridges: readonly string[];
  /** The bridge `Network.bridge()` and `'dhcp'` use without a name; absent when none is configured. */
  readonly defaultBridge?: string;
  /** `Network.nat()` is offered. */
  readonly natNetwork: boolean;
  /** A running machine can be forked. */
  readonly liveDiskCapture: boolean;
  /** A running machine can be snapshotted and restored, memory included. */
  readonly memoryCheckpoint: boolean;
  /** Volumes can be created and mounted. */
  readonly volumes: boolean;
  /** Largest single volume; zero when volumes are unavailable. */
  readonly maxVolumeBytes: bigint;
}

/** A durable host-scoped data disk (ext4), mounted by at most one running machine at a time. */
export interface Volume {
  readonly kind: 'volume';
  /** Host-issued at creation, never reused; a handle selects this exact volume, a name any current one. */
  readonly id: string;
  /** 1-64 of `[A-Za-z0-9_.-]`, not starting with a dot. */
  readonly name: string;
  readonly sizeBytes: bigint;
  /** Owned by a running machine when the host last reported it. */
  readonly mounted: boolean;
}

export interface MachineMount {
  readonly volume: string;
  readonly path: string;
}

/** A running machine's disk and memory at one instant, kept by the host. It can hold credentials. */
export interface Snapshot {
  readonly kind: 'snapshot';
  /** Issued by the host when taken and never reused. */
  readonly id: string;
  readonly name: string;
  readonly sourceMachineId: string;
  /** The sealed generation the source started from; absent for a fork or a restore. */
  readonly diskId?: string;
  readonly createdAt: Date;
  /** A restore takes these. */
  readonly cpus: number;
  readonly memoryMiB: number;
  /** What a restore needs to find unchanged on the host. */
  readonly compatibility: Readonly<Record<string, string>>;
  readonly containsMemory: true;
}

export interface SnapshotOptions {
  /** Bounds the pause, disk capture and memory save; absent selects the host default. */
  readonly timeoutMs?: number;
}

export interface RestoreOptions {
  /** Unique among live machines. */
  readonly name?: string;
  /** Bounds the boot of the restored machine; absent selects the host default. */
  readonly startTimeoutMs?: number;
}

/** What a restored machine still shares with its source. */
export interface RestoreReport {
  /** True only when the guest confirmed that its clock was set to the host's time. */
  readonly clockRefreshed: boolean;
  /** Identity attributes still shared with the source and other restores, e.g. `machine-id`. */
  readonly sharedIdentity: readonly string[];
}

/** One sealed generation of a system disk. */
export interface SystemDisk {
  readonly kind: 'system-disk';
  readonly id: string;
  /** Absent for an imported base. */
  readonly parentId?: string;
  /** sha256 of the whole backing chain. */
  readonly digest: string;
}

/** Bytes as a number or bigint, or a string like `"512MiB"` or `"2GB"` (`B`, `KB`..`TB`, `KiB`..`TiB`). */
export type ByteSize = number | bigint | string;

export interface MachineBuilder extends ImageBoot<MachineBuilder> {
  /** The disk to boot, as returned by `openDisk` or `seal`, or its id. */
  system(disk: SystemDisk | string): MachineBuilder;
  cpus(count: number): MachineBuilder;
  memoryMiB(mebibytes: number): MachineBuilder;
  /** Memory in bytes or as a size string, rounded up to whole MiB. Default 512 MiB. */
  memory(size: ByteSize): MachineBuilder;
  network(plan: NetworkInput): MachineBuilder;
  /** How long `start()` waits for the guest's network, 1 to 600000 ms; default 30 s. Expiry is `network-timeout`. */
  networkTimeoutMs(ms: number): MachineBuilder;
  /**
   * Mounts a volume, or the volume the host knows by that name, at an absolute normalized guest
   * path of at most 255 characters from `[A-Za-z0-9_./-]`, not `/`. Repeatable; no two mounts
   * of one machine may be equal or nested.
   */
  mount(volume: Volume | string, path: string): MachineBuilder;
  /** Retries once after a lost connection; the host replays the original machine. */
  start(): Promise<Machine>;
}

export interface ForkOptions {
  /** The child never inherits the source's name. */
  readonly name?: string;
  /** Absent inherits the source's CPU count. */
  readonly cpus?: number;
  /** Absent inherits the source's memory. */
  readonly memoryMiB?: number;
  /** Like `memoryMiB` but as a size; not combinable with it. */
  readonly memory?: ByteSize;
  /** Absent means no network; the source's attachment is never inherited. */
  readonly network?: NetworkInput;
}

export type MachineState = 'running' | 'stopped' | 'destroyed' | 'cleanup-failed';

export interface Machine extends AsyncDisposable, ImageBooted, Restartable, Committable {
  /** Assigned by the host. */
  readonly id: string;
  readonly name?: string;
  /** The last state the host reported. */
  readonly state: MachineState;
  /** The volumes mounted while it runs; empty once it has stopped. */
  readonly mounts: readonly MachineMount[];
  /** The guest's IPv4 address without prefix; set only while the last observation is `configured`. */
  readonly ip: string | undefined;
  /** The last observation of the guest's network; absent for a machine without one. */
  readonly network: MachineNetwork | undefined;
  /** Reads the host's current state, mounts and network observation. */
  refresh(): Promise<void>;
  /** A string runs through the guest shell. A nonzero exit resolves; transport failures reject. */
  exec(command: readonly string[] | string, options?: ExecOptions): Promise<ExecResult>;
  /** Bounded file transfer in the machine's guest root. */
  readonly files: MachineFiles;
  stop(): Promise<void>;
  /** Shuts the machine down and publishes its disk as the new generation `diskId`. */
  seal(diskId: string): Promise<SystemDisk>;
  /**
   * Boots a running clone from a live capture of the disk (files kept, processes and memory not).
   * The source keeps running, can no longer be sealed; retries once after a lost connection.
   */
  fork(options?: ForkOptions): Promise<Machine>;
  /** Saves this running machine's disk and memory as `name`; retries once after a lost connection. */
  snapshot(name: string, options?: SnapshotOptions): Promise<Snapshot>;
  /** Set only on a machine made by `restore`. A restored machine cannot be sealed. */
  readonly restored?: RestoreReport;
  /** Idempotent. */
  destroy(): Promise<void>;
}

export interface MachineClient extends ImageClient, BuildClient, CommitClient<Machine> {
  negotiate(): Promise<HostCapabilities>;
  openDisk(id: string): Promise<SystemDisk>;
  builder(name?: string): MachineBuilder;
  /** `source` is a machine of this client, or the ID or name of a running machine on the host. */
  fork(source: Machine | string, options?: ForkOptions): Promise<Machine>;
  /** `source` is a machine of this client, or the ID or name of a running machine on the host. */
  snapshot(source: Machine | string, name: string, options?: SnapshotOptions): Promise<Snapshot>;
  openSnapshot(snapshot: Snapshot | string): Promise<Snapshot>;
  /** Machines already restored from it keep running. Resolves with the removed snapshot. */
  removeSnapshot(snapshot: Snapshot | string): Promise<Snapshot>;
  /** Boots a new machine from the snapshot's disk and memory, with no network; retries once. */
  restore(snapshot: Snapshot | string, options?: RestoreOptions): Promise<Machine>;
  /** Needs `negotiate().volumes`. Not retried after a lost connection. */
  createVolume(name: string, size: ByteSize): Promise<Volume>;
  openVolume(volume: Volume | string): Promise<Volume>;
  /** Deletes the volume's data. Resolves with the removed volume. */
  removeVolume(volume: Volume | string): Promise<Volume>;
}
