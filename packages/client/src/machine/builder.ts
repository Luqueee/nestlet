import { randomUUID } from 'node:crypto';
import type { Machine, MachineBuilder, NetworkPlan, SystemDisk } from '../model.js';
import { MachineConfigError, MachineError, mapped } from './errors.js';
import { machineHandle, type Transport } from './machine.js';

const u32 = 0xffff_ffff;

interface Spec {
  readonly name?: string;
  readonly system?: string;
  readonly cpus?: number;
  readonly memoryMiB?: number;
  readonly network?: NetworkPlan;
}

function positive(field: string, value: unknown): number {
  if (typeof value !== 'number' || !Number.isInteger(value) || value < 1 || value > u32)
    throw new MachineConfigError(field, 'must be a positive 32-bit integer');
  return value;
}

export function builder(
  transport: Transport,
  ready: () => Promise<void>,
  live: Set<Machine>,
  spec: Spec,
): MachineBuilder {
  const next = (change: Spec) => builder(transport, ready, live, { ...spec, ...change });
  return {
    system(disk: SystemDisk | string) {
      const id = typeof disk === 'string' ? disk : disk?.kind === 'system-disk' ? disk.id : '';
      if (!id) throw new MachineConfigError('system', 'must be a SystemDisk or a disk id');
      return next({ system: id });
    },
    cpus: (count) => next({ cpus: positive('cpus', count) }),
    memoryMiB: (mebibytes) => next({ memoryMiB: positive('memoryMiB', mebibytes) }),
    network(plan: NetworkPlan) {
      if (plan?.kind !== 'network-plan' || !plan.bridge)
        throw new MachineConfigError('network', 'must be a plan from Network.bridge(..).dhcp()');
      return next({ network: plan });
    },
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
      };
      await ready();
      const send = () =>
        mapped('start', async () => (await transport.machines()).start(request, transport.signal));
      // A lost reply may hide a started machine; the same request_id makes the retry a replay.
      const reply = await send().catch((error: unknown) => {
        if (error instanceof MachineError && error.kind === 'unavailable') return send();
        throw error;
      });
      const result = machineHandle(transport, reply, (done) => live.delete(done));
      live.add(result);
      return result;
    },
  };
}
