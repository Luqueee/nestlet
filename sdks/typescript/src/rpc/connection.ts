import type { Call, Streams } from './call';
import type { WorkspaceOptions, WorkspaceStatus } from '../model/core';

/** The host's machines service. Failures reject with `HostRpcError`. */
export interface MachinesApi {
  /** One unary RPC with its deadline in milliseconds. The wire types stay out of the public types. @internal */
  call: Call;
  /** Client-streaming RPC: sends the parts, resolves with the reply. @internal */
  upload: Streams['upload'];
  /** Server-streaming RPC: the reply parts. @internal */
  download: Streams['download'];
  /** Bidirectional RPC without a deadline. @internal */
  duplex: Streams['duplex'];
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
    /** The host's own text, for people: never interpreted and never exposed, except as diagnostics. */
    readonly detail = '',
    /** The stable reason of the failure (`google.rpc.ErrorInfo.reason`); absent from an old host. */
    readonly reason?: string,
    /** The structured details of the failure (`google.rpc.ErrorInfo.metadata`). */
    readonly metadata: Readonly<Record<string, string>> = {},
  ) {
    super(`Nestlet host RPC failed (gRPC ${code})`);
  }
}
