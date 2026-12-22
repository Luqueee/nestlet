import type { SystemDisk } from '../facade/system_disk';
import type { Call, Streams } from './call';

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
  readonly machines: MachinesApi;
  readonly importDisk?: (
    source: { path: string; id: string; role: string },
    signal: AbortSignal,
  ) => Promise<SystemDisk>;
  /** Asks for a machine no host has, to prove the service answers: it rejects with `HostRpcError`. */
  probe(signal: AbortSignal): Promise<unknown>;
  close(): Promise<void>;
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
