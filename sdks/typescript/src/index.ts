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
  MachineNetwork,
  NetworkInput,
  NetworkPlan,
  NetworkState,
  StaticIpv4,
} from './model/network';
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
  Image,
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

export type { ExecResult } from './facade/exec';
export type { ExecOptions, RestartOptions } from './facade/machines';
export type { BuildHostOptions, RegistryPolicy, SystemOptions } from './model/system';

export type { MachineBuilder, MachineClient, NestletClient } from './model/client';
export type {
  HostAssets,
  HostBackend,
  HostCapabilities,
  Machine,
  ForkOptions,
  MachineMount,
  MachineObserver,
  MachineState,
  NestletClientOptions,
  RestoreOptions,
  RestoreReport,
  Snapshot,
  SnapshotOptions,
  SystemDisk,
  Volume,
  WorkspaceFailure,
  WorkspaceLease,
  WorkspaceOptions,
  WorkspaceState,
  WorkspaceStatus,
} from './model/core';

/** Creates a lazy client. Connecting or launching a host starts only on acquire. */
export function createNestletClient(options: NestletClientOptions): NestletClient {
  return managedClient(hostConnector(options));
}
