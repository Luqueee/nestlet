import type {
  HostCapabilities,
  MachineMount,
  MachineState,
  RestoreReport,
  Snapshot,
  SystemDisk,
  Volume,
} from '../facade/machines';
import type { BuildClient } from './build';
import type { MachineFiles } from './files';
import type { Restartable } from './restart';
import type { MachineNetwork, NetworkInput } from './network';
import type { SystemOptions } from './system';
import type { ExecOptions, ExecResult } from './exec';
import type { CommitClient, Committable } from './commit';
import type { ImageBoot, ImageBooted, ImageClient } from './images';

export type {
  HostCapabilities,
  MachineMount,
  MachineState,
  RestoreReport,
  Snapshot,
  SystemDisk,
  Volume,
};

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
