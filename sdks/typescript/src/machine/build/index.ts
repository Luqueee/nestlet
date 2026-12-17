import { Readable } from 'node:stream';
import type { machineOperations } from '../../facade/machines_ops';
import type { BuildClient, BuildOptions, BuildRequest, BuiltImage } from '../../model/build';
import type { MachineClient } from '../../model/client';
import type { HostCapabilities } from '../../model/core';
import { contextDirectory, contextParts, ignorePatterns } from './context';
import { MachineConfigError, MachineError, failedPrecondition } from '../errors';
import type { Transport } from '../transport';

const maxTimeoutMs = 0xffff_ffff;

type UploadBuild = ReturnType<typeof machineOperations>['uploadBuild'];
type Header = Parameters<UploadBuild>[0];
type Source = NonNullable<Header['source']>;
/** The plan the host renders to a Dockerfile; see `BuildPlan` in the API description. */
export type Plan = Extract<Source, { case: 'plan' }>['value'];

/** How the fluent plans reach the host: not part of the public client. */
export const submitPlan = Symbol('nestlet.submitPlan');
export interface PlanBuilder {
  [submitPlan](tag: string, plan: Plan, options: BuildOptions): Promise<BuiltImage>;
}

/** Whether `client` is the one this module made, which also builds fluent plans. */
export function canPlan(client: MachineClient): client is MachineClient & PlanBuilder {
  return submitPlan in client;
}

function checkTag(tag: unknown): void {
  if (typeof tag !== 'string' || !tag)
    throw new MachineConfigError('tag', 'must be a non-empty string');
}

function checkTimeout(timeoutMs: number | undefined): void {
  if (
    timeoutMs !== undefined &&
    (!Number.isSafeInteger(timeoutMs) || timeoutMs < 0 || timeoutMs > maxTimeoutMs)
  )
    throw new MachineConfigError(
      'timeoutMs',
      'must be a 32-bit unsigned integer; zero selects the host default',
    );
}

function checkOptions({ ignore, network, cache, timeoutMs }: BuildOptions): void {
  if (ignore !== undefined && (!Array.isArray(ignore) || ignore.some((p) => typeof p !== 'string')))
    throw new MachineConfigError('ignore', 'must be an array of strings');
  if (network !== undefined && (typeof network !== 'string' || !network))
    throw new MachineConfigError('network', 'must be a non-empty string');
  if (cache !== undefined && typeof cache !== 'boolean')
    throw new MachineConfigError('cache', 'must be a boolean');
  checkTimeout(timeoutMs);
}

/** Image builds in an isolated build VM of the host. */
export function buildOps(
  transport: Transport,
  negotiate: () => Promise<HostCapabilities>,
  uploadBuild: UploadBuild,
): BuildClient & PlanBuilder {
  /** Sends `source` and the files of the context; the host renders, filters, checks and builds. */
  async function submit(tag: string, source: Source, options: BuildOptions): Promise<BuiltImage> {
    checkOptions(options);
    const { context, ignore, network, cache, timeoutMs } = options;
    const { build, buildNetworks } = await negotiate();
    if (!build)
      throw new MachineError('buildImage', failedPrecondition, { kind: 'unsupported-capability' });
    if (network !== undefined && !buildNetworks.includes(network))
      throw new MachineConfigError('network', 'must be one of negotiate().buildNetworks');
    const directory = context === undefined ? undefined : await contextDirectory(context);
    const patterns = directory === undefined ? [] : await ignorePatterns(directory, ignore);
    const signal = options.signal
      ? AbortSignal.any([transport.signal, options.signal])
      : transport.signal;
    const header = {
      tag,
      source,
      network: network ?? '',
      noCache: cache === false,
      timeoutMs: timeoutMs ?? 0,
      ignore: patterns,
    };
    const parts = directory === undefined ? Readable.from([]) : contextParts(directory, signal);
    return uploadBuild(header, parts, signal);
  }
  return {
    async buildImage(request: BuildRequest) {
      const { tag, dockerfile, ...options } = request;
      checkTag(tag);
      if (typeof dockerfile !== 'string' || !dockerfile)
        throw new MachineConfigError('dockerfile', 'must be a non-empty string');
      return submit(tag, { case: 'dockerfile', value: dockerfile }, options);
    },
    async [submitPlan](tag, plan, options) {
      checkTag(tag);
      return submit(tag, { case: 'plan', value: plan }, options);
    },
  };
}
