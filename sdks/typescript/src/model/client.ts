import type { MachineClientOps } from '../facade/machines_api';
import type { MachineBuilder } from '../facade/machines_builder';
import type { BuildClient } from './build';
import type { Machine, MachineObserver, WorkspaceLease, WorkspaceOptions } from './core';

export type { MachineBuilder };

export interface MachineClient extends MachineClientOps<Machine, MachineBuilder>, BuildClient {
  /** Observes a machine by id without owning it; `not_found` when no machine has that id. */
  open(id: string): Promise<MachineObserver>;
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
