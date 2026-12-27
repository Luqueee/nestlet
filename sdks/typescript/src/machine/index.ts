import type { Machine } from '../model/core';
import type { MachineClient } from '../model/client';
import type { HostConnection } from '../rpc/connection';
import { owned } from './fork';
import { openObserver } from './machine';
import { buildOps } from './build/index';
import { machineOperations, negotiator } from './operations';
import { randomUUID } from 'node:crypto';
import { MachinesService, OwnershipMode } from '../generated/machines_pb';
import { toMachineReply } from '../facade/machine_wire';
import { attachment, networkPlan } from './network';
import { MachineConfigError, MachineError, failedPrecondition, mapped, replayed } from './errors';
import { workloadCalls } from './workload';
import { nonEmpty } from './references';
import type { CreateMachineOptions } from '../model/workload';
import type { Transport } from './transport';

export {
  InvalidReferenceError,
  MachineConfigError,
  MachineError,
  UnsupportedHostError,
} from './errors';
export type { MachineFailureKind } from './errors';
export { Network } from './network';

export type Lifecycle = {
  adopted(): void;
  released(): Promise<void>;
  snapshotCreated(id: string): void;
  snapshotRemoved(id: string): void;
  volumeCreated(id: string): void;
  volumeRemoved(id: string): void;
  run<T>(operation: () => Promise<T>): Promise<T>;
};

function scopedOperations(
  base: Omit<ReturnType<typeof machineOperations>, 'uploadBuild'>,
  lifecycle?: Lifecycle,
) {
  const scoped = <T>(call: () => Promise<T>) => (lifecycle ? lifecycle.run(call) : call());
  return {
    ...base,
    fork: (...args: Parameters<typeof base.fork>) => scoped(() => base.fork(...args)),
    commitMachine: (...args: Parameters<typeof base.commitMachine>) =>
      scoped(() => base.commitMachine(...args)),
    snapshot: (...args: Parameters<typeof base.snapshot>) =>
      scoped(async () => {
        const snapshot = await base.snapshot(...args);
        // A disk snapshot does not need this runtime to stay.
        if (snapshot.containsMemory) lifecycle?.snapshotCreated(snapshot.id);
        return snapshot;
      }),
    async removeSnapshot(...args: Parameters<typeof base.removeSnapshot>) {
      const snapshot = await base.removeSnapshot(...args);
      lifecycle?.snapshotRemoved(snapshot.id);
      return snapshot;
    },
    async createVolume(...args: Parameters<typeof base.createVolume>) {
      const volume = await base.createVolume(...args);
      lifecycle?.volumeCreated(volume.id);
      return volume;
    },
    async removeVolume(...args: Parameters<typeof base.removeVolume>) {
      const volume = await base.removeVolume(...args);
      lifecycle?.volumeRemoved(volume.id);
      return volume;
    },
  };
}

function primaryOperations(
  transport: Transport,
  owner: ReturnType<typeof owned>,
  negotiate: ReturnType<typeof negotiator>,
  lifecycle?: Lifecycle,
) {
  return {
    renewMachineLease: (id: string) => workloadCalls(transport, id).renewLease(),
    deleteMachine: (id: string) =>
      mapped('destroy', async () => {
        await (
          await transport.machines()
        ).call(MachinesService.method.deleteMachine, { machineId: id }, transport.signal, 60_000);
      }),
    createMachine: async (options: CreateMachineOptions) => {
      const { network, lease, detached, mounts, ...fields } = options;
      if (lease && detached) {
        throw new MachineConfigError('detached', 'cannot be combined with lease');
      }
      const mode = detached ? 'detached' : lease ? 'lease' : 'stream';
      const request = {
        ...fields,
        ...attachment(network === undefined ? undefined : networkPlan(network)),
        ...(mounts ? { mounts: mounts.map((mount) => ({ ...mount })) } : {}),
        ownershipMode: {
          stream: OwnershipMode.STREAM,
          lease: OwnershipMode.LEASE,
          detached: OwnershipMode.DETACHED,
        }[mode],
        requestId: options.requestId || randomUUID(),
      };
      const create = async () => {
        if (fields.snapshot && !(await negotiate()).diskSnapshots)
          throw new MachineError('start', failedPrecondition);
        return replayed('start', async () => {
          const reply = await (
            await transport.machines()
          ).call(MachinesService.method.createMachine, request, transport.signal, 180_000);
          return owner.adopt(toMachineReply(reply), undefined, mode);
        });
      };
      return lifecycle ? lifecycle.run(create) : create();
    },
  };
}

/**
 * Machine operations over the client's shared host connection, which `host` opens on first use.
 * `close` destroys the machines still live; the host destroys any that remain with the session.
 */
export function machineClient(
  host: () => Promise<HostConnection>,
  closing: AbortSignal,
  lifecycle?: Lifecycle,
  embedded = false,
): { readonly client: MachineClient; close(): Promise<void> } {
  const machines = async () => (await host()).machines;
  const transport = { machines, signal: closing };
  const live = new Set<Machine>();
  const negotiate = negotiator(transport);
  // The upload is the build's own; the public client does not offer it.
  // eslint-disable-next-line typescript/unbound-method
  const { uploadBuild, ...baseOperations } = machineOperations(transport, negotiate, {
    adopt: (reply, report) => owner.adopt(reply, report),
  });
  const operations = scopedOperations(baseOperations, lifecycle);
  const owner = owned(transport, negotiate, live, { operations, lifecycle });
  return {
    client: {
      async importSystemDisk(source) {
        if (!embedded)
          throw new MachineConfigError('importSystemDisk', 'requires an embedded client');
        const path = nonEmpty('path', source?.path);
        const id = nonEmpty('id', source?.id);
        const role = nonEmpty('role', source?.role);
        closing.throwIfAborted();
        const connection = await host();
        const importDisk = connection.importDisk;
        if (!importDisk)
          throw new MachineConfigError('importSystemDisk', 'requires an embedded client');
        return mapped('importSystemDisk', () => importDisk({ path, id, role }, closing));
      },
      negotiate,
      ...operations,
      open: (id) => openObserver(transport, id, negotiate),
      ...primaryOperations(transport, owner, negotiate, lifecycle),
      ...buildOps(transport, negotiate, uploadBuild),
    },
    async close() {
      const results = await Promise.allSettled([...live].map((machine) => machine.destroy()));
      const errors: unknown[] = [];
      for (const result of results) if (result.status === 'rejected') errors.push(result.reason);
      if (errors.length) throw new AggregateError(errors, 'Machine cleanup failed');
    },
  };
}
