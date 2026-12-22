import type { MachineClientOps } from '../machine/api';
import type { MachineBuilder } from '../machine/builder';
import type { BuildClient } from './build';
import type { Machine, MachineObserver } from './core';
import type { SystemDisk } from '../facade/system_disk';
import type { CreateMachineOptions } from './workload';

export type { MachineBuilder };

export interface SystemDiskSource {
  readonly path: string;
  readonly id: string;
  readonly role: string;
}

export interface MachineClient extends MachineClientOps<Machine, MachineBuilder>, BuildClient {
  /** Imports an independent QCOW2 into this embedded runtime without modifying the source. */
  importSystemDisk(source: SystemDiskSource): Promise<SystemDisk>;
  /** Starts a machine from a system disk or a catalog image, with optional lease ownership. */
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
  close(): Promise<void>;
}
