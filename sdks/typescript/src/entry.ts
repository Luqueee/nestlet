import { isAbsolute } from 'node:path';
import { managedClient } from './client/index';
import { hostConnector } from './host/index';
import { localMachines } from './machine/local';
import type { MountOptions, VolumeOptions } from './machine/options';
import {
  InvalidReferenceError,
  MachineConfigError,
  MachineError,
  Network,
  UnsupportedHostError,
} from './machine/index';
import { dockerfilePlan, imagePlan } from './machine/build/plan';
import type { NetworkInput } from './model/network';
import type { DockerfileOptions, DockerfilePlan, ImagePlan } from './model/build';
import type {
  Image as ImageHandle,
  ImageOptions,
  LoadImageOptions,
  PullImageOptions,
} from './model/images';
import type {
  ByteSize,
  ForkOptions,
  Machine as MachineHandle,
  RestoreOptions,
  Snapshot as SnapshotHandle,
  SystemDisk as SystemDiskHandle,
  Volume as VolumeHandle,
} from './model/core';
import type { MachineBuilder, MachineClient, NestletClient } from './model/client';
import type { CreateMachineOptions } from './model/workload';

export { InvalidReferenceError, MachineConfigError, MachineError, Network, UnsupportedHostError };
export type { MachineFailureKind } from './machine/index';
export type {
  MachineNetwork,
  NetworkInput,
  NetworkPlan,
  NetworkState,
  StaticIpv4,
} from './model/network';
export type {
  BuildOptions,
  BuiltImage,
  DockerfileOptions,
  DockerfilePlan,
  ImagePlan,
} from './model/build';
export type {
  ImageDetail,
  ImageLayer,
  ImageOptions,
  LoadImageOptions,
  PruneReport,
  PullImageOptions,
  RemoveReport,
} from './model/images';
export type { MachineBuilder } from './model/client';
export type {
  ByteSize,
  ForkOptions,
  HostCapabilities,
  MachineMount,
  MachineObserver,
  MachineState,
  RestoreOptions,
  RestoreReport,
  SnapshotOptions,
} from './model/core';
export type {
  FileCapabilities,
  FileReadOptions,
  FileWriteOptions,
  FileWriteResult,
  MachineFiles,
} from './model/files';

export type { ExecResult } from './facade/exec';
export type { ExecOptions, MountOptions, RestartOptions, VolumeOptions } from './machine/options';
export type { VolumeCheckpointMode } from './facade/volume';

export type Machine = MachineHandle;
export type SystemDisk = SystemDiskHandle;
export type Snapshot = SnapshotHandle;
export type Volume = VolumeHandle;
export type Image = ImageHandle;

/**
 * A local image named by tag or digest, as `Machine.start({ image: 'app:latest' })`. A bare
 * string given to `Machine.start` is always a system disk id.
 */
export interface ImageReference {
  readonly image: string;
}

/** A disk snapshot, or its name, as `Machine.start({ snapshot: 'ready' })`. */
export interface SnapshotReference {
  readonly snapshot: Snapshot | string;
}

/** What `Machine.start` accepts; the same defaults and checks as the builder. */
export interface StartOptions {
  readonly name?: string;
  /** Default 1, or what the snapshot's source had. */
  readonly cpus?: number;
  /** Bytes or a size string like `"2GB"`; default 512 MiB, or what the snapshot's source had. */
  readonly memory?: ByteSize;
  readonly network?: NetworkInput;
  /** Wait for the guest's network, at most 600000 ms; 0 selects the host default of 30 s. */
  readonly networkTimeoutMs?: number;
  /** Publishes this guest TCP port (1 to 65535) on a host loopback endpoint; needs `Network.nat()`. */
  readonly forward?: number;
  /** Directory volumes to mount; `readOnly` and the guest owner are as in `MachineBuilder.mount`. */
  readonly mounts?: readonly ({
    readonly volume: Volume | string;
    readonly path: string;
  } & MountOptions)[];
}

// One client per socket value. shortcut: entries are never evicted, so a process that cycles
// through many sockets keeps a lazy idle client for each.
const clients = new Map<string, NestletClient>();

/** The shared machines client for `NESTLET_SOCKET`. Creating it performs no I/O. */
function machines(): MachineClient {
  const socket = process.env.NESTLET_SOCKET;
  const dataDir = process.env.NESTLET_DATA_DIR;
  if (dataDir !== undefined && !isAbsolute(dataDir))
    throw new MachineConfigError('NESTLET_DATA_DIR', 'must be the absolute path of a directory');
  if (socket === undefined) return localMachines();
  if (dataDir !== undefined)
    throw new MachineConfigError(
      'NESTLET_DATA_DIR',
      'belongs to the embedded runtime; unset it to use the host in NESTLET_SOCKET',
    );
  if (!isAbsolute(socket))
    throw new MachineConfigError('NESTLET_SOCKET', 'must be the absolute path of a host socket');
  let client = clients.get(socket);
  if (client === undefined) {
    client = managedClient(hostConnector({ socketPath: socket }));
    clients.set(socket, client);
  }
  return client.machines;
}

const builder = (name?: string): MachineBuilder => machines().builder(name);

/** A Machine also has a `snapshot`: its method. */
const isSnapshotReference = (source: object): source is SnapshotReference =>
  'snapshot' in source && typeof source.snapshot !== 'function';

function bootFrom(
  plan: MachineBuilder,
  source: SystemDisk | Image | ImageReference | SnapshotReference | string,
): MachineBuilder {
  if (typeof source !== 'object' || source === null) return plan.system(source);
  if ('image' in source) {
    const imaged = plan.image(source.image);
    // The host refuses two sources; dropping one here would hide the mistake.
    return isSnapshotReference(source) ? imaged.snapshot(source.snapshot) : imaged;
  }
  if (isSnapshotReference(source)) return plan.snapshot(source.snapshot);
  return source.kind === 'image' ? plan.image(source) : plan.system(source);
}

function configured(plan: MachineBuilder, options: StartOptions): MachineBuilder {
  const { cpus, memory, network, networkTimeoutMs, forward, mounts = [] } = options;
  let result = plan;
  if (cpus !== undefined) result = result.cpus(cpus);
  if (memory !== undefined) result = result.memory(memory);
  if (network !== undefined) result = result.network(network);
  if (networkTimeoutMs !== undefined) result = result.networkTimeoutMs(networkTimeoutMs);
  if (forward !== undefined) result = result.forward(forward);
  for (const { volume, path, ...mountOptions } of mounts)
    result = result.mount(volume, path, mountOptions);
  return result;
}

/** Machines on the local managed host, or the host named by `NESTLET_SOCKET`. */
export const Machine = {
  /** Starts a machine from a system disk or a catalog image, with optional lease ownership. */
  create: async (options: CreateMachineOptions): Promise<Machine> =>
    machines().createMachine(options),
  /** Renews a lease created by this client or another client of the same host. */
  renewLease: (id: string) => machines().renewMachineLease(id),
  /** Releases a machine created by this client or another client of the same host. */
  delete: (id: string) => machines().deleteMachine(id),
  /** Nothing starts until `.start()`. */
  builder,
  /**
   * Boots a system disk (a handle or id string), a local image (an `Image` handle, which pins
   * its digest, or `{ image: 'tag-or-digest' }`) or a disk snapshot (`{ snapshot }`). Image machines take directory mounts and NAT,
   * but not bridge networking.
   */
  async start(
    source: SystemDisk | Image | ImageReference | SnapshotReference | string,
    options: StartOptions = {},
  ): Promise<Machine> {
    return configured(bootFrom(builder(options.name), source), options).start();
  },
  /** `source` is a machine or the id or name of a running machine on the host. */
  fork: async (source: Machine | string, options?: ForkOptions): Promise<Machine> =>
    machines().fork(source, options),
  /** Continues a snapshot taken with `{ memory: true }`. */
  restore: async (snapshot: Snapshot | string, options?: RestoreOptions): Promise<Machine> =>
    machines().restore(snapshot, options),
};

export const SystemDisk = {
  open: async (id: string): Promise<SystemDisk> => machines().openDisk(id),
};

export const Snapshot = {
  /** The caller's snapshots: those of disks, and those with memory of this session. */
  list: async (): Promise<readonly Snapshot[]> => machines().listSnapshots(),
  open: async (snapshot: Snapshot | string): Promise<Snapshot> => machines().openSnapshot(snapshot),
  remove: async (snapshot: Snapshot | string): Promise<Snapshot> =>
    machines().removeSnapshot(snapshot),
};

/** The host's verified local OCI image catalog. Handles are host-scoped; `Machine.start` boots one. */
export const Image = {
  /** Streams an OCI layout tar into the catalog, optionally tagging it. */
  load: async (path: string, options?: LoadImageOptions) => machines().loadImage(path, options),
  /** Writes the image to a new file at `path`; never overwrites. */
  save: async (image: Image | string, path: string, options?: ImageOptions): Promise<void> =>
    machines().saveImage(image, path, options),
  /** Fetches an image from a registry the host permits; see `MachineClient.pullImage`. */
  pull: async (reference: string, options?: PullImageOptions) =>
    machines().pullImage(reference, options),
  list: async () => machines().listImages(),
  inspect: async (image: Image | string) => machines().inspectImage(image),
  tag: async (image: Image | string, tag: string) => machines().tagImage(image, tag),
  remove: async (image: Image | string) => machines().removeImage(image),
  prune: async () => machines().pruneImages(),
  /**
   * A build plan from a local image: an `Image` handle (its digest is pinned) or a tag or digest
   * string. Steps are immutable and do no I/O until `.build(tag, options)`, which needs
   * `negotiate().build`; the base must already be in the catalog.
   */
  from: (base: Image | string): ImagePlan => imagePlan(machines, base),
  /** Builds from the Dockerfile at `path`; the context defaults to its directory. */
  dockerfile: (path: string, options?: DockerfileOptions): DockerfilePlan =>
    dockerfilePlan(machines, path, options),
};

export const Volume = {
  create: async (name: string, options?: VolumeOptions): Promise<Volume> =>
    machines().createVolume(name, options),
  open: async (volume: Volume | string): Promise<Volume> => machines().openVolume(volume),
  remove: async (volume: Volume | string): Promise<Volume> => machines().removeVolume(volume),
};
