import type { HostCapabilities } from '../facade/capabilities';
import type { ExecResult } from '../facade/exec';
import type { FileWriteResult } from '../facade/files';
import type { Image, ImageDetail, PruneReport, RemoveReport } from '../facade/image';
import type { MachineReply } from '../facade/machine';
import type {
  ExecOptions,
  FileReadOptions,
  FileWriteOptions,
  ForkOptions,
  ImageOptions,
  LoadImageOptions,
  PullImageOptions,
  RestartOptions,
  RestoreOptions,
  SnapshotOptions,
  VolumeOptions,
} from './options';
import type { Snapshot } from '../facade/snapshot';
import type { SystemDisk } from '../facade/system_disk';
import type { Volume } from '../facade/volume';

export interface MachineFiles {
  /** Reads the whole file into memory. */
  read(path: string, options?: FileReadOptions): Promise<Uint8Array>;
  /** Creates the file or atomically replaces it; the parent directory must exist. A string is UTF-8. A link at the final component is refused. */
  write(
    path: string,
    data: Uint8Array | string,
    options?: FileWriteOptions,
  ): Promise<FileWriteResult>;
  /** Streams the local regular file `localPath` (never a link, directory or pipe) to `remotePath` like `write`. A file that changes size while it is sent aborts the upload and leaves nothing. The only operation that reads a caller-selected local path. */
  upload(
    localPath: string,
    remotePath: string,
    options?: FileWriteOptions,
  ): Promise<FileWriteResult>;
}

export interface MachineHandleOps<M> {
  /** Returns a machine as the host last observed it. */
  refresh(): Promise<void>;
  /** Runs one command as guest root and returns when it ends or a bound is hit. */
  exec(command: readonly string[] | string, options?: ExecOptions): Promise<ExecResult>;
  /** Powers the guest off gracefully and keeps the machine's disk under the host. */
  stop(): Promise<void>;
  /** Gracefully shuts down and publishes the machine's overlay as a new generation. */
  seal(diskId: string): Promise<SystemDisk>;
  /** Stops the machine if needed and discards everything it owns. Idempotent. */
  destroy(): Promise<void>;
  /**
   * Boot a STOPPED machine again from the disks it kept: a cold boot, so memory and processes
   * are gone and the disk is as the guest left it. The machine keeps its id and name. Only a
   * machine that never had a volume can restart (FAILED_PRECONDITION otherwise).
   * A failed boot leaves the machine STOPPED with its disks, ready for another try.
   */
  restart(options?: RestartOptions): Promise<void>;
  readonly files: MachineFiles;
  /**
   * Cold boots a new machine from a consistent view of a running machine's disk. Never copies
   * RAM or processes, never publishes a disk or snapshot, and leaves the source running.
   * Replay rules are those of CreateMachine.
   */
  fork(options?: ForkOptions): Promise<M>;
  /**
   * Saves a running machine's disk under a name and keeps the machine running. The snapshot stays
   * until it is removed, and a builder's `snapshot` starts machines from it. With `memory` it also
   * saves the memory, for `restore`, and lives for the host session only.
   */
  snapshot(name: string, options?: SnapshotOptions): Promise<Snapshot>;
  /**
   * Publishes the filesystem of a running image machine as a new local image: one layer over
   * the image the machine booted, holding what it added, changed and deleted, taken from one
   * crash-consistent view of its disk (the guest is told to sync and its CPUs pause while the
   * disk file is copied). The machine keeps running and its state is unchanged. Nothing is
   * tagged unless the whole commit succeeds. The layer is computed in the isolated build VM.
   *   FAILED_PRECONDITION "unsupported capability: commit ..." when the host has no build VM;
   *   FAILED_PRECONDITION when the machine is not running or does not run an image (a system
   *   disk machine is sealed, not committed); INVALID_ARGUMENT for a bad tag; NOT_FOUND for an
   *   unknown machine; ABORTED when the layer computation fails; DEADLINE_EXCEEDED on timeout;
   *   RESOURCE_EXHAUSTED when storage runs out.
   */
  commit(tag: string, options?: ImageOptions): Promise<Image>;
}

export interface MachineClientOps<M, B> {
  negotiate(): Promise<HostCapabilities>;
  /** Resolves a system disk generation in the host's store. */
  openDisk(id: string): Promise<SystemDisk>;
  /**
   * Boots a machine from a sealed disk on a fresh private overlay. A repeated request_id with
   * identical input returns the original machine; with different input, ALREADY_EXISTS.
   */
  builder(name?: string): B;
  /** Lists the machines of the host, in machine_id order, one page at a time. */
  listMachines(): Promise<readonly MachineReply[]>;
  /**
   * Cold boots a new machine from a consistent view of a running machine's disk. Never copies
   * RAM or processes, never publishes a disk or snapshot, and leaves the source running.
   * Replay rules are those of CreateMachine.
   */
  fork(source: M | string, options?: ForkOptions): Promise<M>;
  /**
   * Saves a running machine's disk under a name and keeps the machine running. The snapshot stays
   * until it is removed, and a builder's `snapshot` starts machines from it. With `memory` it also
   * saves the memory, for `restore`, and lives for the host session only.
   */
  snapshot(source: M | string, name: string, options?: SnapshotOptions): Promise<Snapshot>;
  /** Lists the snapshots of the host, in id order. */
  listSnapshots(): Promise<readonly Snapshot[]>;
  /** Resolves a snapshot by name, optionally pinned to the id it was issued for. */
  openSnapshot(snapshot: Snapshot | string): Promise<Snapshot>;
  /** Deletes the snapshot. Machines already started or restored from it keep running. */
  removeSnapshot(snapshot: Snapshot | string): Promise<Snapshot>;
  /**
   * Starts a new machine from the disk and memory of a snapshot taken with `memory`. Never falls
   * back to a cold boot.
   */
  restore(snapshot: Snapshot | string, options?: RestoreOptions): Promise<M>;
  /**
   * Registers a host directory under `name`, or creates a managed one when no `path` is given;
   * the returned volume reports the directory's path. ALREADY_EXISTS for a taken name; the host
   * rejects paths the caller cannot access.
   */
  createVolume(name: string, options?: VolumeOptions): Promise<Volume>;
  /** Resolves a volume by name, optionally pinned to the id it was issued for. */
  openVolume(volume: Volume | string): Promise<Volume>;
  /** Removes the registration; the directory and its contents are never deleted. FAILED_PRECONDITION "volume in use" while mounted. */
  removeVolume(volume: Volume | string): Promise<Volume>;
  /** Streams the OCI layout tar at `path` into the host's catalog, where it is verified. Needs `negotiate().images`; not retried after a lost connection. */
  loadImage(path: string, options?: LoadImageOptions): Promise<Image>;
  /** Writes the image as an OCI layout tar to a new file at `path`, atomically. An existing path is never overwritten and a failed save leaves no file. */
  saveImage(image: Image | string, path: string, options?: ImageOptions): Promise<void>;
  /** Lists the images in the host's catalog. */
  listImages(): Promise<readonly Image[]>;
  /** Returns an image with its layers and config. */
  inspectImage(image: Image | string): Promise<ImageDetail>;
  /** Points a tag at the image; a moved tag leaves the old content in place. */
  tagImage(image: Image | string, tag: string): Promise<Image>;
  /**
   * A tag reference only removes that tag. A digest reference deletes the content and every tag
   * on it, unless a machine uses it: FAILED_PRECONDITION "image in use: <reference>".
   */
  removeImage(image: Image | string): Promise<RemoveReport>;
  /**
   * Download an image from a registry the host's policy names, verify every digest and add
   * it to the catalog under its reference as a tag (none for a reference by digest).
   */
  pullImage(reference: string, options?: PullImageOptions): Promise<Image>;
  /** Deletes untagged, unused images and reports what was freed. */
  pruneImages(): Promise<PruneReport>;
  /**
   * Publishes the filesystem of a running image machine as a new local image: one layer over
   * the image the machine booted, holding what it added, changed and deleted, taken from one
   * crash-consistent view of its disk (the guest is told to sync and its CPUs pause while the
   * disk file is copied). The machine keeps running and its state is unchanged. Nothing is
   * tagged unless the whole commit succeeds. The layer is computed in the isolated build VM.
   *   FAILED_PRECONDITION "unsupported capability: commit ..." when the host has no build VM;
   *   FAILED_PRECONDITION when the machine is not running or does not run an image (a system
   *   disk machine is sealed, not committed); INVALID_ARGUMENT for a bad tag; NOT_FOUND for an
   *   unknown machine; ABORTED when the layer computation fails; DEADLINE_EXCEEDED on timeout;
   *   RESOURCE_EXHAUSTED when storage runs out.
   */
  commitMachine(machine: M | string, tag: string, options?: ImageOptions): Promise<Image>;
}
