import { randomUUID } from 'node:crypto';
import type { Image } from '../model/images';
import type { NetworkInput, NetworkPlan } from '../model/network';
import type { HostCapabilities, Machine, MachineBuilder, SystemDisk } from '../model/core';
import { target } from './images';
import { InvalidReferenceError, MachineConfigError, replayed } from './errors';
import type { MachineReply } from '../facade/machine';
import type { ImageTarget, MachineMountRequest } from '../rpc/connection';
import type { Transport } from './machine';
import { networkPlan, requireNetwork } from './network';
import { mebibytes as toMebibytes } from './size';
import { addMount } from './volume';

const u32 = 0xffff_ffff;
const maxNetworkTimeoutMs = 600_000;

/** Used when a machine sets no CPU count or memory. */
export const defaultCpus = 1;
export const defaultMemoryMiB = 512;

interface Spec {
  readonly name?: string;
  readonly system?: string;
  readonly image?: Image | string;
  readonly cpus?: number;
  readonly memoryMiB?: number;
  readonly network?: NetworkPlan;
  readonly networkTimeoutMs?: number;
  readonly mounts?: readonly MachineMountRequest[];
}

export function positive(field: string, value: unknown): number {
  if (typeof value !== 'number' || !Number.isInteger(value) || value < 1 || value > u32)
    throw new MachineConfigError(field, 'must be a positive 32-bit integer');
  return value;
}

/** What a builder needs from its client. */
export interface BuilderContext {
  readonly transport: Transport;
  readonly ready: () => Promise<HostCapabilities>;
  readonly adopt: (reply: MachineReply) => Machine;
  /** Checks an image against the host and returns what the request carries. */
  readonly bind: (operation: string, image: unknown) => Promise<ImageTarget>;
}

/** Exactly one boot source, and no network or mounts with an image; checked before any request. */
function bootSource(spec: Spec): { system: string } | { image: Image | string } {
  const { system, image } = spec;
  if (system !== undefined && image !== undefined)
    throw new MachineConfigError('image', 'cannot be combined with system');
  if (image !== undefined) {
    if (spec.network) throw new MachineConfigError('network', 'is unsupported for image machines');
    if (spec.mounts?.length)
      throw new MachineConfigError('mounts', 'are unsupported for image machines');
    return { image };
  }
  if (system === undefined) throw new MachineConfigError('system', 'or image is required');
  return { system };
}

export function builder(context: BuilderContext, spec: Spec): MachineBuilder {
  const { transport, ready, adopt, bind } = context;
  const next = (change: Spec) => builder(context, { ...spec, ...change });
  return {
    system(disk: SystemDisk | string) {
      const id = typeof disk === 'string' ? disk : disk?.kind === 'system-disk' ? disk.id : '';
      if (!id) throw new InvalidReferenceError('system', 'must be a SystemDisk or a disk id');
      return next({ system: id });
    },
    image(image: Image | string) {
      target(image);
      return next({ image });
    },
    cpus: (count) => next({ cpus: positive('cpus', count) }),
    memoryMiB: (mebibytes) => next({ memoryMiB: positive('memoryMiB', mebibytes) }),
    memory: (size) => next({ memoryMiB: toMebibytes('memory', size) }),
    network: (plan: NetworkInput) => next({ network: networkPlan(plan) }),
    networkTimeoutMs(ms) {
      if (typeof ms !== 'number' || !Number.isInteger(ms) || ms < 1 || ms > maxNetworkTimeoutMs)
        throw new MachineConfigError(
          'networkTimeoutMs',
          'must be a positive integer of at most 600000',
        );
      return next({ networkTimeoutMs: ms });
    },
    mount: (volume, path) => next({ mounts: addMount(spec.mounts ?? [], volume, path) }),
    async start() {
      const boot = bootSource(spec);
      const common = {
        requestId: randomUUID(),
        ...(spec.name === undefined ? {} : { name: spec.name }),
        cpus: spec.cpus ?? defaultCpus,
        memoryMiB: spec.memoryMiB ?? defaultMemoryMiB,
        ...(spec.network ? { network: spec.network } : {}),
        networkTimeoutMs: spec.networkTimeoutMs ?? 0,
        mounts: spec.mounts ?? [],
      };
      requireNetwork('start', spec.network, await ready());
      const request =
        'image' in boot
          ? { ...common, image: await bind('start', boot.image) }
          : { ...common, diskId: boot.system };
      return adopt(
        await replayed('start', async () =>
          (await transport.machines()).start(request, transport.signal),
        ),
      );
    },
  };
}
