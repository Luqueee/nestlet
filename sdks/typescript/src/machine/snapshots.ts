import { randomUUID } from 'node:crypto';
import type { HostCapabilities } from '../facade/capabilities';
import type { MachineReply } from '../facade/machine';
import { toMachineReply } from '../facade/machine_wire';
import type { RestoreOptions, SnapshotOptions } from '../facade/machines';
import type { RestoreReport, Snapshot } from '../facade/snapshot';
import { toRestoreReport, toSnapshot } from '../facade/snapshot_wire';
import { MachinesService } from '../generated/machines_pb';
import type { Machine } from '../model/core';
import { InvalidReferenceError, mapped, replayed } from './errors';
import { namedRef, nonEmpty, optionalString, u32 } from './references';
import type { Transport } from './transport';

type Gate = (operation: string, capability: keyof HostCapabilities) => Promise<unknown>;

function sourceId(source: Machine | string): string {
  const id = typeof source === 'string' ? source : source?.id;
  if (typeof id !== 'string' || !id || (typeof source !== 'string' && !source.fork))
    throw new InvalidReferenceError('source', 'must be a Machine or a machine ID or name');
  return id;
}

type Hooks = { adopt: (reply: MachineReply, report?: RestoreReport) => Machine };
interface Context {
  readonly t: Transport;
  readonly gate: Gate;
  readonly hooks: Hooks;
}

async function createSnapshot(
  { t, gate }: Context,
  source: Machine | string,
  name: string,
  options: SnapshotOptions,
): Promise<Snapshot> {
  const request = {
    requestId: randomUUID(),
    source: sourceId(source),
    name: nonEmpty('name', name),
    timeoutMs: u32('timeoutMs', options.timeoutMs),
  };
  await gate('snapshot', 'memoryCheckpoint');
  const deadline = Math.max(300000, request.timeoutMs + 30000);
  return replayed('snapshot', async () =>
    toSnapshot(
      await (
        await t.machines()
      ).call(MachinesService.method.createSnapshot, request, t.signal, deadline),
    ),
  );
}

async function restoreSnapshot(
  { t, gate, hooks }: Context,
  snapshot: Snapshot | string,
  options: RestoreOptions,
): Promise<Machine> {
  const ref = namedRef('snapshot', 'snapshot', snapshot);
  const request = {
    requestId: randomUUID(),
    snapshot: ref.name,
    name: optionalString('name', options.name),
    startTimeoutMs: u32('startTimeoutMs', options.startTimeoutMs),
    snapshotId: ref.id,
  };
  await gate('restore', 'memoryCheckpoint');
  const deadline = Math.max(360000, request.startTimeoutMs + 30000);
  return replayed('restore', async () => {
    const reply = await (
      await t.machines()
    ).call(MachinesService.method.restoreSnapshot, request, t.signal, deadline);
    if (!reply.machine) throw new Error('Invalid Nestlet restore result');
    return hooks.adopt(toMachineReply(reply.machine), toRestoreReport(reply));
  });
}

/** Snapshots of running machines; the host validates names and owns the rules between fields. */
export function snapshotOperations(t: Transport, gate: Gate, hooks: Hooks) {
  const cx = { t, gate, hooks };
  return {
    /**
     * Saves a running machine's disk and memory at one paused instant under a host-scoped name
     * and keeps the machine running. Snapshots live for the host session, not beyond it.
     */
    snapshot: (source: Machine | string, name: string, options: SnapshotOptions = {}) =>
      createSnapshot(cx, source, name, options),
    /** Resolves a snapshot by name, optionally pinned to the id it was issued for. */
    async openSnapshot(snapshot: Snapshot | string): Promise<Snapshot> {
      const request = namedRef('snapshot', 'name', snapshot);
      return mapped('openSnapshot', async () =>
        toSnapshot(
          await (
            await t.machines()
          ).call(MachinesService.method.getSnapshot, request, t.signal, 5000),
        ),
      );
    },
    /** Deletes the snapshot. Machines already restored from it keep running. */
    async removeSnapshot(snapshot: Snapshot | string): Promise<Snapshot> {
      const request = namedRef('snapshot', 'snapshot', snapshot);
      return mapped('removeSnapshot', async () =>
        toSnapshot(
          await (
            await t.machines()
          ).call(MachinesService.method.deleteSnapshot, request, t.signal, 5000),
        ),
      );
    },
    /** Starts a new machine from a snapshot's disk and memory. Never falls back to a cold boot. */
    restore: (snapshot: Snapshot | string, options: RestoreOptions = {}) =>
      restoreSnapshot(cx, snapshot, options),
  };
}
