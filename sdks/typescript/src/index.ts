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

export type { MachineBuilder, MachineClient, NestletClient } from './model/client';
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
export type { ImageReference, StartOptions } from './entry';

/**
 * Creates a lazy client. Connecting or launching a host starts on the first machine call; creating
 * and closing a client contacts nothing. Without options it uses the standard socket, else a
 * private host (see `NestletClientOptions`), and fails with `HostSetupError` when none can run.
 */
export function createNestletClient(options: NestletClientOptions = {}): NestletClient {
  if ('host' in options && options.host !== undefined)
    throw new TypeError(
      'The `host` option was removed in 0.4.0: the host finds its own assets and configuration (run `nestlet daemon install`); pass `socketPath` only to use a host you run',
    );
  return managedClient(hostConnector(options));
}
