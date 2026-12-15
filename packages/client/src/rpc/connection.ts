import type { BuiltImage } from '../model/build';
import type { FileWriteResult } from '../model/files';
import type { Image, ImageDetail, PruneReport, RemoveReport } from '../model/images';
import type {
  HostCapabilities,
  MachineMount,
  MachineState,
  RestoreReport,
  Snapshot,
  SystemDisk,
  Volume,
  WorkspaceOptions,
  WorkspaceStatus,
} from '../model/core';
import type { MachineNetwork, NetworkPlan } from '../model/network';
import type { ExecOptions, ExecResult } from '../model/exec';

/** What a request sends to select a volume or snapshot; an empty `id` selects by name alone. */
export interface Reference {
  readonly name: string;
  readonly id: string;
}

/** An image as the host names it; `hostId` is empty for a caller-typed string. */
export interface ImageTarget {
  readonly hostId: string;
  readonly reference: string;
}

/** A mount as a request sends it; an empty `volumeId` selects the volume by name alone. */
export interface MachineMountRequest extends MachineMount {
  readonly volumeId: string;
}

export interface MachineReply {
  readonly id: string;
  readonly name?: string;
  readonly state: MachineState;
  readonly mounts: readonly MachineMount[];
  readonly imageDigest?: string;
  readonly network?: MachineNetwork;
}

/** The host's machines service. Failures reject with `HostRpcError`. */
export interface MachinesApi {
  negotiate(signal: AbortSignal): Promise<HostCapabilities>;
  openDisk(id: string, signal: AbortSignal): Promise<SystemDisk>;
  start(
    request: {
      readonly requestId: string;
      readonly name?: string;
      readonly cpus: number;
      readonly memoryMiB: number;
      readonly network?: NetworkPlan;
      /** Zero selects the host default. */
      readonly networkTimeoutMs: number;
      readonly mounts: readonly MachineMountRequest[];
    } & ({ readonly diskId: string } | { readonly image: ImageTarget }),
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
  restart(id: string, startTimeoutMs: number, signal: AbortSignal): Promise<MachineReply>;
  fork(
    request: {
      readonly requestId: string;
      readonly source: string;
      readonly name?: string;
      readonly cpus: number;
      readonly memoryMiB: number;
      readonly network?: NetworkPlan;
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
  openSnapshot(snapshot: Reference, signal: AbortSignal): Promise<Snapshot>;
  removeSnapshot(snapshot: Reference, signal: AbortSignal): Promise<Snapshot>;
  restore(
    request: {
      readonly requestId: string;
      readonly snapshot: string;
      /** Empty selects the snapshot by name alone. */
      readonly snapshotId: string;
      readonly name?: string;
      readonly startTimeoutMs: number;
    },
    signal: AbortSignal,
  ): Promise<{ readonly machine: MachineReply; readonly report: RestoreReport }>;
  createVolume(name: string, sizeBytes: bigint, signal: AbortSignal): Promise<Volume>;
  openVolume(volume: Reference, signal: AbortSignal): Promise<Volume>;
  removeVolume(volume: Reference, signal: AbortSignal): Promise<Volume>;
  /** Sends the first chunk as the header with `tag`, then `chunks` as data. */
  loadImage(chunks: AsyncIterable<Uint8Array>, tag: string, signal: AbortSignal): Promise<Image>;
  saveImage(image: ImageTarget, signal: AbortSignal): AsyncIterable<Uint8Array>;
  /** An empty `platform` selects the host's own. */
  pullImage(reference: string, platform: string, signal: AbortSignal): Promise<Image>;
  listImages(signal: AbortSignal): Promise<readonly Image[]>;
  inspectImage(image: ImageTarget, signal: AbortSignal): Promise<ImageDetail>;
  tagImage(image: ImageTarget, tag: string, signal: AbortSignal): Promise<Image>;
  commitMachine(
    request: { readonly machineId: string; readonly tag: string },
    signal: AbortSignal,
  ): Promise<Image>;
  removeImage(image: ImageTarget, signal: AbortSignal): Promise<RemoveReport>;
  pruneImages(signal: AbortSignal): Promise<PruneReport>;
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
  seal(id: string, diskId: string, signal: AbortSignal): Promise<SystemDisk>;
  destroy(id: string, signal: AbortSignal): Promise<MachineReply>;
  /** Extends the machine's lease; a machine the host reclaimed comes back `destroyed`. */
  renew(id: string, signal: AbortSignal): Promise<MachineReply>;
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
