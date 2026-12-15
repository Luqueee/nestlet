import { managedClient } from './client/index.js';
import { hostConnector } from './host/index.js';
import type { NestletClient, NestletClientOptions } from './model.js';

export {
  InvalidReferenceError,
  MachineConfigError,
  MachineError,
  Network,
  UnsupportedHostError,
  type MachineFailureKind,
} from './machine/index.js';

export type {
  BuildCapabilities,
  BuildClient,
  BuildOptions,
  BuildRequest,
  BuiltImage,
  DockerfileOptions,
  DockerfilePlan,
  ImagePlan,
} from './build-model.js';

export type {
  Image,
  ImageDetail,
  ImageLayer,
  ImageOptions,
  LoadImageOptions,
  PruneReport,
  PullImageOptions,
  RemoveReport,
} from './image-model.js';

export type {
  FileCapabilities,
  FileReadOptions,
  FileWriteOptions,
  FileWriteResult,
  MachineFiles,
} from './file-model.js';

export type { RestartOptions } from './restart-model.js';
export type { BuildHostOptions, RegistryPolicy, SystemOptions } from './system-model.js';

export type {
  HostAssets,
  ExecOptions,
  ExecResult,
  HostBackend,
  HostCapabilities,
  Machine,
  MachineBuilder,
  ForkOptions,
  MachineClient,
  MachineMount,
  MachineState,
  NestletClient,
  NestletClientOptions,
  NetworkPlan,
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
} from './model.js';

/** Creates a lazy client. Connecting or launching a host starts only on acquire. */
export function createNestletClient(options: NestletClientOptions): NestletClient {
  return managedClient(hostConnector(options));
}
