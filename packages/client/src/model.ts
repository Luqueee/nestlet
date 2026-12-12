export interface HostAssets {
  readonly kernel: string;
  readonly initramfs: string;
  readonly bootImage: string;
  readonly blankDisk: string;
  readonly cacheDir: string;
  readonly mkfsExt4?: string;
}

export interface HostBackend {
  readonly kind: 'qemu';
  readonly qemu?: string;
  readonly qemuImg?: string;
}

export type NestletClientOptions =
  | { readonly socketPath: string; readonly host?: never }
  | {
      readonly socketPath?: never;
      readonly host: {
        readonly executable: string;
        readonly assets: HostAssets;
        readonly backend: HostBackend;
        readonly images: Readonly<Record<string, string>>;
      };
    };

export interface WorkspaceOptions {
  readonly imageId: string;
  readonly argv: readonly string[];
  readonly guestTcpPort: number;
  readonly env?: Readonly<Record<string, string>>;
}

export interface MacosWorkspaceOptions {
  readonly bundleId: string;
  readonly argv: readonly string[];
  readonly env?: Readonly<Record<string, string>>;
}

export type WorkspaceState =
  | 'starting'
  | 'running'
  | 'failed'
  | 'releasing'
  | 'released'
  | 'cleanup-failed';

export interface WorkspaceStatus {
  readonly state: WorkspaceState;
  readonly endpoint?: { readonly host: '127.0.0.1'; readonly port: number };
  readonly primaryFailure?: string;
  readonly cleanupFailure?: string;
}

export interface WorkspaceLease {
  readonly id: string;
  readonly status: WorkspaceStatus;
  readonly failed: Promise<never>;
  /** Waits for the forwarded endpoint, not for application readiness. */
  ready(options?: {
    readonly signal?: AbortSignal;
  }): Promise<{ readonly host: '127.0.0.1'; readonly port: number }>;
  release(): Promise<void>;
}

/** A macOS workspace has no forwarded endpoint: it is running once its status says so. */
export type MacosWorkspaceLease = Omit<WorkspaceLease, 'ready'>;

export interface NestletClient {
  acquire(
    workspace: WorkspaceOptions,
    options?: { readonly signal?: AbortSignal },
  ): Promise<WorkspaceLease>;
  acquireMacos(
    workspace: MacosWorkspaceOptions,
    options?: { readonly signal?: AbortSignal },
  ): Promise<MacosWorkspaceLease>;
  close(): Promise<void>;
}
