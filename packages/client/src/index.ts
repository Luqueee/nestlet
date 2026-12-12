import { managedClient } from './client/index.js';
import { hostConnector } from './host/index.js';
import type { NestletClient, NestletClientOptions } from './model.js';

export type {
  HostAssets,
  HostBackend,
  MacosWorkspaceLease,
  MacosWorkspaceOptions,
  NestletClient,
  NestletClientOptions,
  WorkspaceLease,
  WorkspaceOptions,
  WorkspaceState,
  WorkspaceStatus,
} from './model.js';

/** Creates a lazy client. Connecting or launching a host starts only on acquire. */
export function createNestletClient(options: NestletClientOptions): NestletClient {
  return managedClient(hostConnector(options));
}
