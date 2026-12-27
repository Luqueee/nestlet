import type { NetworkInput } from './network';

/** Machine creation fields accepted by the host. Exactly one image or disk source is required. */
export interface CreateMachineOptions {
  readonly requestId?: string;
  readonly name?: string;
  readonly diskId?: string;
  readonly image?: { readonly hostId?: string; readonly reference: string };
  /** The name of a disk snapshot to start from instead of `diskId` or `image`. */
  readonly snapshot?: string;
  readonly cpus?: number;
  readonly memoryMib?: number;
  readonly network?: NetworkInput;
  readonly mounts?: readonly {
    readonly volume?: string;
    readonly volumeId?: string;
    readonly path: string;
    readonly readOnly?: boolean;
    readonly guestUid?: number;
    readonly guestGid?: number;
  }[];
  readonly startTimeoutMs?: number;
  readonly networkTimeoutMs?: number;
  readonly guestTcpPort?: number;
  readonly lease?: boolean;
  /**
   * The host keeps the machine until it is deleted (`destroy`, `deleteMachine`); closing the client or
   * abandoning the handle leaves it running. When the host stops, an image machine without volumes or a
   * bridge keeps its disks and the next host lists it as stopped. Cannot be combined with `lease`.
   */
  readonly detached?: boolean;
}

/** The generated protocol carries these workload fields without SDK-side policy. */
export interface WorkloadOptions {
  readonly requestId?: string;
  readonly imageDefault?: boolean;
  readonly argv?: readonly string[];
  readonly env?: readonly { readonly key: string; readonly value: string }[];
  readonly cwd?: string;
  readonly user?: string;
  readonly releaseOnExit?: boolean;
}

export interface WorkloadStatus {
  readonly state: 'starting' | 'running' | 'exited' | 'failed';
  readonly exit?: { readonly code?: number; readonly signal?: number };
  readonly failure?: string;
  readonly cleanupFailure?: string;
  readonly releaseOnExit: boolean;
}
