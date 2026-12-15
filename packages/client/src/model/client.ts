import type { ByteSize, ForkOptions, RestoreOptions, SnapshotOptions } from '../facade/machines';
import type { MachineBuilder } from '../facade/machines_builder';
import type { HostCapabilities } from '../facade/capabilities';
import type { Volume } from '../facade/volume';
import type { Snapshot } from '../facade/snapshot';
import type { SystemDisk } from '../facade/system_disk';
import type { BuildClient } from './build';
import type { CommitClient } from './commit';
import type { ImageClient } from './images';
import type { Machine, WorkspaceLease, WorkspaceOptions } from './core';

export type { MachineBuilder };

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

export interface NestletClient {
  /** Machines booted from system disks. Nothing connects until the first call. */
  readonly machines: MachineClient;
  acquire(
    workspace: WorkspaceOptions,
    options?: { readonly signal?: AbortSignal },
  ): Promise<WorkspaceLease>;
  close(): Promise<void>;
}
