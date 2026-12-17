import type { ByteSize, ForkOptions, RestoreOptions, SnapshotOptions } from '../facade/machines';
import type { HostCapabilities } from '../facade/capabilities';
import type { MachineMount, Volume } from '../facade/volume';
import type { MachineHandleOps } from '../facade/machines_api';
import type { MachineState } from '../facade/machine';
import type { RestoreReport, Snapshot } from '../facade/snapshot';
import type { SystemDisk } from '../facade/system_disk';
import type { MachineForward, MachineNetwork } from './network';
import type { MachineProcess, ProcessOptions } from './process';
import type { SystemOptions } from './system';
import type { WorkloadOptions, WorkloadStatus } from './workload';

export type {
  ByteSize,
  ForkOptions,
  HostCapabilities,
  MachineMount,
  MachineState,
  RestoreOptions,
  RestoreReport,
  Snapshot,
  SnapshotOptions,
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
        /** Lease time-to-live in milliseconds; the host's own default when absent. */
        readonly leaseMs?: number;
        /** Machine records the host keeps; the host's own default when absent. */
        readonly maxRecords?: number;
        /** Machines running at once; the host's own default when absent. */
        readonly maxActive?: number;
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

export interface Machine extends AsyncDisposable, MachineHandleOps<Machine> {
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
  /**
   * Where the host published the forward requested with `forward(port)`: a loopback endpoint, as
   * last reported; absent without a forward and once the machine is not running. It never means
   * the service in the guest is ready.
   */
  readonly forward: MachineForward | undefined;
  /** Digest of the image the machine booted; absent for a system-disk machine. */
  readonly imageDigest?: string;
  /** Set only on a machine made by `restore`. A restored machine cannot be sealed. */
  readonly restored?: RestoreReport;
  /**
   * Stops keeping the machine alive without destroying it: cancels the owner stream and leaves
   * the machine to the host's reclaim, and closing the client no longer destroys it. Calls on the
   * handle keep working until the host has reclaimed the machine.
   */
  abandon(): void;
  /** Starts the primary workload. */
  startWorkload(options: WorkloadOptions): Promise<WorkloadStatus>;
  /** Reads the primary workload status from the host. */
  workload(): Promise<WorkloadStatus | undefined>;
  /** Extends a lease-owned machine's host-enforced lease. */
  renewLease(): Promise<number | undefined>;
  /**
   * Starts an interactive process in the running machine and resolves once the guest has started
   * it; see `ProcessOptions` for its directory, user and terminal. Ending, cancelling or killing it
   * kills it; a machine that stops, restarts or is destroyed ends it. A host or guest without the
   * capability fails with kind `unsupported-capability`.
   */
  spawn(argv: readonly string[], options?: ProcessOptions): Promise<MachineProcess>;
}

/** A read-only view of a machine by id. It owns nothing: closing the client or reading it never changes the machine. */
export interface MachineObserver {
  readonly id: string;
  readonly name?: string;
  /** The state the host reported at the last `refresh`. */
  readonly state: MachineState;
  readonly mounts: readonly MachineMount[];
  /** The guest's IPv4 address without prefix; set only while the last observation is `configured`. */
  readonly ip: string | undefined;
  readonly network: MachineNetwork | undefined;
  /** The forward published at the last `refresh`; absent once the machine is not running. */
  readonly forward: MachineForward | undefined;
  /** Digest of the image the machine booted; absent for a system-disk machine. */
  readonly imageDigest?: string;
  /** Reads the primary workload status from the host. */
  workload(): Promise<WorkloadStatus | undefined>;
  /** Asks the host again. A machine that is gone fails with `not_found`. */
  refresh(): Promise<void>;
}
