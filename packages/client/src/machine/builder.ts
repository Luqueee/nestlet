import { randomUUID } from 'node:crypto';
import type { Machine, MachineBuilder, MachineMount, NetworkPlan, SystemDisk } from '../model.js';
import { MachineConfigError, replayed } from './errors.js';
import type { MachineReply } from '../rpc/connection.js';
import type { Transport } from './machine.js';
import { addMount } from './volume.js';

const u32 = 0xffff_ffff;

interface Spec {
  readonly name?: string;
  readonly system?: string;
  readonly cpus?: number;
  readonly memoryMiB?: number;
  readonly network?: NetworkPlan;
  readonly mounts?: readonly MachineMount[];
}

export function positive(field: string, value: unknown): number {
  if (typeof value !== 'number' || !Number.isInteger(value) || value < 1 || value > u32)
    throw new MachineConfigError(field, 'must be a positive 32-bit integer');
  return value;
}

export function networkPlan(plan: NetworkPlan): NetworkPlan {
  if (plan?.kind !== 'network-plan' || !plan.bridge)
    throw new MachineConfigError('network', 'must be a plan from Network.bridge(..).dhcp()');
  return plan;
}

export function builder(
  transport: Transport,
  ready: () => Promise<void>,
  adopt: (reply: MachineReply) => Machine,
  spec: Spec,
): MachineBuilder {
  const next = (change: Spec) => builder(transport, ready, adopt, { ...spec, ...change });
  return {
    system(disk: SystemDisk | string) {
      const id = typeof disk === 'string' ? disk : disk?.kind === 'system-disk' ? disk.id : '';
      if (!id) throw new MachineConfigError('system', 'must be a SystemDisk or a disk id');
      return next({ system: id });
    },
    cpus: (count) => next({ cpus: positive('cpus', count) }),
    memoryMiB: (mebibytes) => next({ memoryMiB: positive('memoryMiB', mebibytes) }),
    network: (plan: NetworkPlan) => next({ network: networkPlan(plan) }),
    mount: (volume, path) => next({ mounts: addMount(spec.mounts ?? [], volume, path) }),
    async start() {
      if (spec.system === undefined) throw new MachineConfigError('system', 'is required');
      if (spec.cpus === undefined) throw new MachineConfigError('cpus', 'is required');
      if (spec.memoryMiB === undefined) throw new MachineConfigError('memoryMiB', 'is required');
      const request = {
        requestId: randomUUID(),
        ...(spec.name === undefined ? {} : { name: spec.name }),
        diskId: spec.system,
        cpus: spec.cpus,
        memoryMiB: spec.memoryMiB,
        ...(spec.network ? { bridge: spec.network.bridge } : {}),
        mounts: spec.mounts ?? [],
      };
      await ready();
      return adopt(
        await replayed('start', async () =>
          (await transport.machines()).start(request, transport.signal),
        ),
      );
    },
  };
}
