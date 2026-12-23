// The public option types of the machines client and the `ByteSize` they share.
import type { VolumeCheckpointMode } from '../facade/volume';
import type { NetworkInput } from './plans';

/** Bytes as a number or bigint, or a string like `"512MiB"` or `"2GB"` (`B`, `KB`..`TB`, `KiB`..`TiB`). */
export type ByteSize = number | bigint | string;

export interface ExecOptions {
  /** Zero selects the host default. */
  readonly timeoutMs?: number;
  /** Per-stream cap; zero selects the host default. Excess is dropped and reported. */
  readonly maxOutputBytes?: number;
}

export interface FileReadOptions {
  /** Zero selects the host default; above the host's maximum is INVALID_ARGUMENT. */
  readonly maxBytes?: number;
}

export interface FileWriteOptions {
  /** Permission bits; zero means 0644. */
  readonly mode?: number;
}

export interface ForkOptions {
  /** Optional name of the child; the child never inherits the source's name. */
  readonly name?: string;
  /** Zero inherits the source's CPU count. */
  readonly cpus?: number;
  /** Zero inherits the source's memory. */
  readonly memoryMiB?: number;
  /** Like the member above but as a size; not combinable with it. */
  readonly memory?: ByteSize;
  /**
   * Absent means no network. The source's network is never inherited and a source attached
   * to a bridge is rejected with FAILED_PRECONDITION.
   */
  readonly network?: NetworkInput;
  /**
   * What the child does with the source's directory mounts: `'shared'` mounts the same live
   * directories, `'copy'` gives it independent copies. Required when the source has mounts.
   */
  readonly volumeMode?: VolumeCheckpointMode;
}

export interface ImageOptions {
  /** Aborting cancels the call. */
  readonly signal?: AbortSignal;
}

export interface LoadImageOptions {
  /** Optional tag to apply once the image is verified. */
  readonly tag?: string;
  /** Aborting cancels the call. */
  readonly signal?: AbortSignal;
}

export interface PullImageOptions {
  /** `linux/<arch>`; the host runs only its own architecture. Absent selects it. */
  readonly platform?: string;
  /** Aborting cancels the call. */
  readonly signal?: AbortSignal;
}

export interface RestartOptions {
  /** Zero selects the host default. */
  readonly startTimeoutMs?: number;
  /** Aborting cancels the call. */
  readonly signal?: AbortSignal;
}

export interface RestoreOptions {
  /** Optional name of the new machine; unique among live machines. */
  readonly name?: string;
  /** Bounds the boot of the restored machine; absent selects the host default. */
  readonly startTimeoutMs?: number;
}

export interface SnapshotOptions {
  /**
   * Also saves the memory, so that `restore` continues the machine where it was. Default false:
   * only the disk. Not available for a machine that runs an image.
   */
  readonly memory?: boolean;
  /** Bounds the pause, disk capture and memory save; absent selects the host default. */
  readonly timeoutMs?: number;
  /**
   * What a snapshot with memory does with the machine's directory mounts: `'shared'` keeps
   * referring to the same live directories, `'copy'` takes independent copies. Required then when
   * the machine has mounts. A disk snapshot never contains them and takes no mode.
   */
  readonly volumeMode?: VolumeCheckpointMode;
}

/** Options of `createVolume`. */
export interface VolumeOptions {
  /**
   * Absolute host directory to register; the host checks it against the caller's own access.
   * Absent creates a managed directory, whose path the returned volume reports.
   */
  readonly path?: string;
}

/** How one volume is mounted. */
export interface MountOptions {
  /** Mount read-only; default read-write. */
  readonly readOnly?: boolean;
  /** Owner the guest sees on the files; default 0. */
  readonly guestUid?: number;
  /** Group the guest sees on the files; default 0. */
  readonly guestGid?: number;
}
