import type { MacosWorkspaceOptions, WorkspaceOptions, WorkspaceStatus } from '../model.js';

export interface HostConnection {
  readonly socketPath: string;
  start(id: string, options: WorkspaceOptions, signal: AbortSignal): Promise<WorkspaceStatus>;
  startMacos(
    id: string,
    options: MacosWorkspaceOptions,
    signal: AbortSignal,
  ): Promise<WorkspaceStatus>;
  inspect(id: string, signal: AbortSignal): Promise<WorkspaceStatus>;
  renew(id: string, signal: AbortSignal): Promise<number>;
  release(id: string, signal: AbortSignal): Promise<WorkspaceStatus>;
  close(options: { readonly retain: boolean }): Promise<void>;
}

export type HostConnector = (signal: AbortSignal) => Promise<HostConnection>;

export class HostRpcError extends Error {
  constructor(readonly code: number) {
    super(`Nestlet host RPC failed (gRPC ${code})`);
  }
}
