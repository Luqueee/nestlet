import type { Call } from './call';
import type { BuiltImage } from '../model/build';
import type { FileWriteResult } from '../model/files';
import type { Image } from '../model/images';
import type { HostCapabilities, WorkspaceOptions, WorkspaceStatus } from '../model/core';

/** An image as the host names it; `hostId` is empty for a caller-typed string. */
export interface ImageTarget {
  readonly hostId: string;
  readonly reference: string;
}

/** The host's machines service. Failures reject with `HostRpcError`. */
export interface MachinesApi {
  /** One unary RPC with its deadline in milliseconds. The wire types stay out of the public types. @internal */
  call: Call;
  negotiate(signal: AbortSignal): Promise<HostCapabilities>;
  /** Sends the first chunk as the header with `tag`, then `chunks` as data. */
  loadImage(chunks: AsyncIterable<Uint8Array>, tag: string, signal: AbortSignal): Promise<Image>;
  saveImage(image: ImageTarget, signal: AbortSignal): AsyncIterable<Uint8Array>;
  /** Resolves with the whole file; `maxBytes` zero selects the host default. */
  readFile(id: string, path: string, maxBytes: number, signal: AbortSignal): Promise<Uint8Array>;
  /** Sends the header, then `chunks` as data, and resolves with the stored size. */
  writeFile(
    header: { readonly machineId: string; readonly path: string; readonly mode: number },
    chunks: AsyncIterable<Uint8Array>,
    signal: AbortSignal,
  ): Promise<FileWriteResult>;
  /** Sends the header, then `chunks` (one tar) as data; `timeoutMs` zero selects the host default. */
  buildImage(
    header: {
      readonly tag: string;
      readonly dockerfile: string;
      readonly network: string;
      readonly noCache: boolean;
      readonly timeoutMs: number;
    },
    chunks: AsyncIterable<Uint8Array>,
    signal: AbortSignal,
  ): Promise<BuiltImage>;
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
