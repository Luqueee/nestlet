import { isAbsolute } from 'node:path';
import { createNestletClient } from './index.js';
import {
  MachineConfigError,
  MachineError,
  Network,
  UnsupportedHostError,
} from './machine/index.js';
import type { Image as ImageHandle, ImageOptions, LoadImageOptions } from './image-model.js';
import type {
  ByteSize,
  ForkOptions,
  Machine as MachineHandle,
  MachineBuilder,
  MachineClient,
  NestletClient,
  NetworkPlan,
  RestoreOptions,
  Snapshot as SnapshotHandle,
  SystemDisk as SystemDiskHandle,
  Volume as VolumeHandle,
} from './model.js';

export { MachineConfigError, MachineError, Network, UnsupportedHostError };
export type { MachineFailureKind } from './machine/index.js';
export type {
  ImageDetail,
  ImageLayer,
  ImageOptions,
  LoadImageOptions,
  PruneReport,
  RemoveReport,
} from './image-model.js';
export type {
  ByteSize,
  ExecOptions,
  ExecResult,
  ForkOptions,
  HostCapabilities,
  MachineBuilder,
  MachineMount,
  MachineState,
  NetworkPlan,
  RestoreOptions,
  RestoreReport,
  SnapshotOptions,
} from './model.js';

export type Machine = MachineHandle;
export type SystemDisk = SystemDiskHandle;
export type Snapshot = SnapshotHandle;
export type Volume = VolumeHandle;
export type Image = ImageHandle;

/** What `Machine.start` accepts; the same defaults and checks as the builder. */
export interface StartOptions {
  readonly name?: string;
  /** Default 1. */
  readonly cpus?: number;
  /** Bytes or a size string like `"2GB"`; default 512 MiB. */
  readonly memory?: ByteSize;
  readonly network?: NetworkPlan;
  readonly mounts?: readonly { readonly volume: Volume | string; readonly path: string }[];
}

// One client per socket value. shortcut: entries are never evicted, so a process that cycles
// through many sockets keeps a lazy idle client for each.
const clients = new Map<string, NestletClient>();

/** The shared machines client for `NESTLET_SOCKET`. Creating it performs no I/O. */
function machines(): MachineClient {
  const socket = process.env.NESTLET_SOCKET;
  if (socket === undefined || !isAbsolute(socket))
    throw new MachineConfigError('NESTLET_SOCKET', 'must be the absolute path of a host socket');
  let client = clients.get(socket);
  if (client === undefined) {
    client = createNestletClient({ socketPath: socket });
    clients.set(socket, client);
  }
  return client.machines;
}

const builder = (name?: string): MachineBuilder => machines().builder(name);

/** Machines booted from system disks, bound to the host named by `NESTLET_SOCKET`. */
export const Machine = {
  /** Nothing starts until `.start()`. */
  builder,
  async start(system: SystemDisk | string, options: StartOptions = {}): Promise<Machine> {
    const { name, cpus, memory, network, mounts = [] } = options;
    let plan = builder(name).system(system);
    if (cpus !== undefined) plan = plan.cpus(cpus);
    if (memory !== undefined) plan = plan.memory(memory);
    if (network !== undefined) plan = plan.network(network);
    for (const mount of mounts) plan = plan.mount(mount.volume, mount.path);
    return plan.start();
  },
  /** `source` is a machine or the id or name of a running machine on the host. */
  fork: async (source: Machine | string, options?: ForkOptions): Promise<Machine> =>
    machines().fork(source, options),
  restore: async (snapshot: Snapshot | string, options?: RestoreOptions): Promise<Machine> =>
    machines().restore(snapshot, options),
};

export const SystemDisk = {
  open: async (id: string): Promise<SystemDisk> => machines().openDisk(id),
};

export const Snapshot = {
  open: async (name: string): Promise<Snapshot> => machines().openSnapshot(name),
  remove: async (snapshot: Snapshot | string): Promise<Snapshot> =>
    machines().removeSnapshot(snapshot),
};

/** The host's verified local OCI image catalog. Handles are host-scoped; images cannot be started yet. */
export const Image = {
  /** Streams an OCI layout tar into the catalog, optionally tagging it. */
  load: async (path: string, options?: LoadImageOptions) => machines().loadImage(path, options),
  /** Writes the image to a new file at `path`; never overwrites. */
  save: async (image: Image | string, path: string, options?: ImageOptions): Promise<void> =>
    machines().saveImage(image, path, options),
  list: async () => machines().listImages(),
  inspect: async (image: Image | string) => machines().inspectImage(image),
  tag: async (image: Image | string, tag: string) => machines().tagImage(image, tag),
  remove: async (image: Image | string) => machines().removeImage(image),
  prune: async () => machines().pruneImages(),
};

export const Volume = {
  create: async (name: string, size: ByteSize): Promise<Volume> =>
    machines().createVolume(name, size),
  open: async (name: string): Promise<Volume> => machines().openVolume(name),
  remove: async (volume: Volume | string): Promise<Volume> => machines().removeVolume(volume),
};
