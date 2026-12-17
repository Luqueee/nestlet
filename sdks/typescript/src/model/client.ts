import type { MachineClientOps } from '../facade/machines_api';
import type { MachineBuilder } from '../facade/machines_builder';
import type { BuildClient } from './build';
import type { Machine, MachineObserver, WorkspaceLease, WorkspaceOptions } from './core';
import type { CreateMachineOptions } from './workload';

export type { MachineBuilder };

export interface MachineClient extends MachineClientOps<Machine, MachineBuilder>, BuildClient {
  /** Starts a machine, including a configured image or lease ownership. */
  createMachine(options: CreateMachineOptions): Promise<Machine>;
  /** Renews a lease by ID, including one created by another client. */
  renewMachineLease(id: string): Promise<number | undefined>;
  /** Releases a machine by ID, including one created by another client. */
  deleteMachine(id: string): Promise<void>;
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
