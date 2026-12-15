import type { HostCapabilities, Machine } from '../model/core';
import type { Image, ImageOptions } from '../model/images';
import { MachineError, failedPrecondition, mapped } from './errors';
import { nonEmpty } from './images';
import { sourceId } from './references';
import type { Transport } from './machine';

/** Publishes a running image machine as an image; the machine keeps running. Not retried. */
export function commitOps(transport: Transport, negotiate: () => Promise<HostCapabilities>) {
  return {
    commitMachine: async (
      machine: Machine | string,
      tag: string,
      options: ImageOptions = {},
    ): Promise<Image> => {
      const request = { machineId: sourceId(machine), tag: nonEmpty('tag', tag) };
      // A machine this client stopped or destroyed is no source; the host would refuse it too.
      if (typeof machine !== 'string' && machine.state !== 'running')
        throw new MachineError('commitMachine', failedPrecondition);
      if (!(await negotiate()).commit)
        throw new MachineError('commitMachine', failedPrecondition, {
          kind: 'unsupported-capability',
        });
      const signal = options.signal
        ? AbortSignal.any([transport.signal, options.signal])
        : transport.signal;
      return mapped('commitMachine', async () =>
        (await transport.machines()).commitMachine(request, signal),
      );
    },
  };
}
