import type { machineOperations } from '../../facade/machines_ops';
import type { BuildClient, BuildRequest } from '../../model/build';
import type { HostCapabilities } from '../../model/core';
import { contextDirectory, ignoreRules, withContext } from './context';
import { MachineConfigError, MachineError, failedPrecondition } from '../errors';
import type { Transport } from '../transport';

const maxTimeoutMs = 0xffff_ffff;

function checkTimeout(timeoutMs: number | undefined): void {
  if (
    timeoutMs !== undefined &&
    (!Number.isSafeInteger(timeoutMs) || timeoutMs < 1 || timeoutMs > maxTimeoutMs)
  )
    throw new MachineConfigError('timeoutMs', 'must be a positive 32-bit integer');
}

function checkOptions({ ignore, network, cache, timeoutMs }: BuildRequest): void {
  if (ignore !== undefined && (!Array.isArray(ignore) || ignore.some((p) => typeof p !== 'string')))
    throw new MachineConfigError('ignore', 'must be an array of strings');
  if (network !== undefined && (typeof network !== 'string' || !network))
    throw new MachineConfigError('network', 'must be a non-empty string');
  if (cache !== undefined && typeof cache !== 'boolean')
    throw new MachineConfigError('cache', 'must be a boolean');
  checkTimeout(timeoutMs);
}

function checkRequest(request: BuildRequest): void {
  const { tag, dockerfile } = request;
  if (typeof tag !== 'string' || !tag)
    throw new MachineConfigError('tag', 'must be a non-empty string');
  if (typeof dockerfile !== 'string' || !dockerfile)
    throw new MachineConfigError('dockerfile', 'must be a non-empty string');
  checkOptions(request);
}

/** Image builds in an isolated build VM of the host. */
export function buildOps(
  transport: Transport,
  negotiate: () => Promise<HostCapabilities>,
  uploadBuild: ReturnType<typeof machineOperations>['uploadBuild'],
): BuildClient {
  return {
    async buildImage(request) {
      checkRequest(request);
      const { tag, dockerfile, context, ignore, network, cache, timeoutMs } = request;
      const { build, buildNetworks, maxContextBytes } = await negotiate();
      if (!build)
        throw new MachineError('buildImage', failedPrecondition, {
          kind: 'unsupported-capability',
        });
      if (network !== undefined && !buildNetworks.includes(network))
        throw new MachineConfigError('network', 'must be one of negotiate().buildNetworks');
      const directory = context === undefined ? undefined : await contextDirectory(context);
      const source =
        directory === undefined
          ? undefined
          : { directory, ignore: await ignoreRules(directory, ignore) };
      const signal = request.signal
        ? AbortSignal.any([transport.signal, request.signal])
        : transport.signal;
      const header = {
        tag,
        dockerfile,
        network: network ?? '',
        noCache: cache === false,
        timeoutMs: timeoutMs ?? 0,
      };
      return withContext(source, maxContextBytes, signal, (chunks) =>
        uploadBuild(header, chunks, signal),
      );
    },
  };
}
