import type { MachineClientOps } from '../facade/machines_api';
import type { MachineBuilder } from '../facade/machines_builder';
import type { BuildClient } from './build';
import type { Machine, WorkspaceLease, WorkspaceOptions } from './core';

export type { MachineBuilder };

export interface MachineClient extends MachineClientOps<Machine, MachineBuilder>, BuildClient {}

export interface NestletClient {
  /** Machines booted from system disks. Nothing connects until the first call. */
  readonly machines: MachineClient;
  acquire(
    workspace: WorkspaceOptions,
    options?: { readonly signal?: AbortSignal },
  ): Promise<WorkspaceLease>;
  close(): Promise<void>;
}
