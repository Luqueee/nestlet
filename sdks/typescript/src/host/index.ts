import { connect } from 'node:net';
import { isAbsolute, join } from 'node:path';
import type { HostConnector } from '../rpc/connection';
import type { NestletClientOptions } from '../model/core';
import { channel } from '../rpc/channel';
import { launchManaged, refusalNoted, systemHost, systemTrust, type SystemSocket } from './managed';

/** `$XDG_RUNTIME_DIR/nestlet/host.sock`, where a systemd-held or foreground host listens. */
function standardSocket(): string | undefined {
  const runtime = process.env.XDG_RUNTIME_DIR;
  return runtime && isAbsolute(runtime) ? join(runtime, 'nestlet/host.sock') : undefined;
}

/** Whether something accepts connections at `path`; the connection is closed at once. */
function accepts(path: string, signal: AbortSignal): Promise<boolean> {
  return new Promise((resolve) => {
    const socket = connect({ path, signal });
    socket.once('connect', () => {
      socket.destroy();
      resolve(true);
    });
    socket.once('error', () => resolve(false));
  });
}

/**
 * Explicit `socketPath`, else the standard socket when it accepts a connection (the system host's
 * when root owns it, then the user's), else a private user `nestlet-host --managed` from `PATH`.
 * `system` is the system host's socket; only tests change it.
 */
export function hostConnector(
  options: NestletClientOptions = {},
  system: SystemSocket = systemHost,
): HostConnector {
  return async (signal) => {
    signal.throwIfAborted();
    if (options.socketPath !== undefined) {
      if (
        typeof options.socketPath !== 'string' ||
        !isAbsolute(options.socketPath) ||
        options.socketPath.includes('\0')
      )
        throw new Error('Invalid Nestlet socket path');
      return channel(options.socketPath);
    }
    const trust = await systemTrust(system);
    if (trust === true && (await accepts(system.path, signal))) return channel(system.path);
    const standard = standardSocket();
    if (standard !== undefined && (await accepts(standard, signal))) return channel(standard);
    signal.throwIfAborted();
    return launchManaged(signal).catch((error: unknown) => {
      throw refusalNoted(error, system, trust);
    });
  };
}
