import { isAbsolute } from 'node:path';
import type { HostConnector } from '../rpc/connection.js';
import type { NestletClientOptions } from '../model.js';
import { launch } from './launch.js';
import { channel } from '../rpc/channel.js';

export function hostConnector(options: NestletClientOptions): HostConnector {
  return async (signal) => {
    signal.throwIfAborted();
    if (options.socketPath !== undefined) {
      if (
        typeof options.socketPath !== 'string' ||
        !isAbsolute(options.socketPath) ||
        options.socketPath.includes('\0') ||
        options.host !== undefined
      )
        throw new Error('Invalid Nestlet socket path');
      return channel(options.socketPath);
    }
    return launch(options.host, signal);
  };
}
