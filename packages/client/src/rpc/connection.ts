import type {
  ExecOptions,
  ExecResult,
  HostCapabilities,
  MachineMount,
  MachineState,
  RestoreReport,
  Snapshot,
  SystemDisk,
  Volume,
  WorkspaceOptions,
  WorkspaceStatus,
} from '../model.js';

export interface MachineReply {
  readonly id: string;
  readonly name?: string;
  readonly state: MachineState;
  readonly mounts: readonly MachineMount[];
}

/** The host's machines service. Failures reject with `HostRpcError`. */
export interface MachinesApi {
  negotiate(signal: AbortSignal): Promise<HostCapabilities>;
  openDisk(id: string, signal: AbortSignal): Promise<SystemDisk>;
  start(
    request: {
      readonly requestId: string;
      readonly name?: string;
      readonly diskId: string;
      readonly cpus: number;
      readonly memoryMiB: number;
      readonly bridge?: string;
      readonly mounts: readonly MachineMount[];
    },
    signal: AbortSignal,
  ): Promise<MachineReply>;
  inspect(id: string, signal: AbortSignal): Promise<MachineReply>;
  exec(
    id: string,
    command: { readonly argv: readonly string[] } | { readonly shell: string },
    options: ExecOptions,
    signal: AbortSignal,
  ): Promise<ExecResult>;
  stop(id: string, signal: AbortSignal): Promise<MachineReply>;
  fork(
    request: {
      readonly requestId: string;
      readonly source: string;
      readonly name?: string;
      readonly cpus: number;
      readonly memoryMiB: number;
      readonly bridge?: string;
    },
    signal: AbortSignal,
  ): Promise<MachineReply>;
  snapshot(
    request: {
      readonly requestId: string;
      readonly source: string;
      readonly name: string;
      readonly timeoutMs: number;
    },
    signal: AbortSignal,
  ): Promise<Snapshot>;
  openSnapshot(name: string, signal: AbortSignal): Promise<Snapshot>;
  removeSnapshot(name: string, signal: AbortSignal): Promise<Snapshot>;
  restore(
    request: {
      readonly requestId: string;
      readonly snapshot: string;
      readonly name?: string;
      readonly startTimeoutMs: number;
    },
    signal: AbortSignal,
  ): Promise<{ readonly machine: MachineReply; readonly report: RestoreReport }>;
  createVolume(name: string, sizeBytes: bigint, signal: AbortSignal): Promise<Volume>;
  openVolume(name: string, signal: AbortSignal): Promise<Volume>;
  removeVolume(name: string, signal: AbortSignal): Promise<Volume>;
  seal(id: string, diskId: string, signal: AbortSignal): Promise<SystemDisk>;
  destroy(id: string, signal: AbortSignal): Promise<MachineReply>;
}

export interface HostConnection {
  readonly socketPath: string;
  readonly machines: MachinesApi;
  start(id: string, options: WorkspaceOptions, signal: AbortSignal): Promise<WorkspaceStatus>;
  inspect(id: string, signal: AbortSignal): Promise<WorkspaceStatus>;
  renew(id: string, signal: AbortSignal): Promise<number>;
  release(id: string, signal: AbortSignal): Promise<WorkspaceStatus>;
  close(options: { readonly retain: boolean }): Promise<void>;
}

export type HostConnector = (signal: AbortSignal) => Promise<HostConnection>;

export class HostRpcError extends Error {
  constructor(
    readonly code: number,
    /** The host's own text; only the machine layer may interpret it, never expose it. */
    readonly detail = '',
  ) {
    super(`Nestlet host RPC failed (gRPC ${code})`);
  }
}
