import { isAbsolute } from 'node:path';
import type { HostConnector } from '../rpc/connection';
import type { NestletClientOptions } from '../model/core';
import { channel } from '../rpc/channel';
import { embedded } from './embedded';

/** An explicit socket borrows that host; otherwise use a private in-process runtime. */
export function hostConnector(options: NestletClientOptions = {}): HostConnector {
  return async (signal) => {
    signal.throwIfAborted();
    if (options.socketPath !== undefined) {
      if (options.dataDir !== undefined || options.imageCacheLimitMiB !== undefined)
        throw new Error(
          '`dataDir` and `imageCacheLimitMiB` belong to the embedded runtime, not to an external host',
        );
      if (
        typeof options.socketPath !== 'string' ||
        !isAbsolute(options.socketPath) ||
        options.socketPath.includes('\0')
      )
        throw new Error('Invalid Nestlet socket path');
      return channel(options.socketPath);
    }
    return embedded(signal, options);
  };
}
