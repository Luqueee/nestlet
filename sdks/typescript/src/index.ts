import { managedClient } from './client/index';
import { hostConnector } from './host/index';
import type { NestletClientOptions } from './model/core';
import type { NestletClient } from './model/client';

export {
  InvalidReferenceError,
  MachineConfigError,
  MachineError,
  Network,
  UnsupportedHostError,
  type MachineFailureKind,
} from './machine/index';

export type {
  MachineForward,
  MachineNetwork,
  NetworkInput,
  NetworkPlan,
  NetworkState,
  StaticIpv4,
} from './model/network';
export type {
  MachineProcess,
  ProcessExit,
  ProcessInput,
  ProcessOptions,
  TerminalSize,
} from './model/process';
export type {
  BuildCapabilities,
  BuildClient,
  BuildOptions,
  BuildRequest,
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

export type {
  FileCapabilities,
  FileReadOptions,
  FileWriteOptions,
  FileWriteResult,
  MachineFiles,
} from './model/files';

export type { CreateMachineOptions, WorkloadOptions, WorkloadStatus } from './model/workload';

export type { ExecResult } from './facade/exec';
export type { ExecOptions, MountOptions, RestartOptions, VolumeOptions } from './machine/options';
export type { VolumeCheckpointMode } from './facade/volume';

export type {
  MachineBuilder,
  MachineClient,
  NestletClient,
  SystemDiskSource,
} from './model/client';
export type {
  HostCapabilities,
  ForkOptions,
  MachineMount,
  MachineObserver,
  MachineState,
  NestletClientOptions,
  RestoreOptions,
  RestoreReport,
  SnapshotOptions,
} from './model/core';

export { HostSetupError } from './host/errors';
export { Image, Machine, Snapshot, SystemDisk, Volume } from './entry';
export type { ImageReference, SnapshotReference, StartOptions } from './entry';

/** Creates a lazy client. Without a socket it owns an embedded runtime, started on first use. */
export function createNestletClient(options: NestletClientOptions = {}): NestletClient {
  if ('host' in options && options.host !== undefined)
    throw new TypeError(
      'The `host` option is unsupported; pass `socketPath` to use an external host',
    );
  return managedClient(hostConnector(options), undefined, options.socketPath === undefined);
}
