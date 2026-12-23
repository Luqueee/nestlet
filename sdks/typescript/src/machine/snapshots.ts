import { randomUUID } from 'node:crypto';
import type { HostCapabilities } from '../facade/capabilities';
import type { MachineReply } from '../facade/machine';
import { toMachineReply } from '../facade/machine_wire';
import type { RestoreOptions, SnapshotOptions } from './options';
import type { RestoreReport, Snapshot } from '../facade/snapshot';
import { toRestoreReport, toSnapshot } from '../facade/snapshot_wire';
import { MachinesService } from '../generated/machines_pb';
import { SnapshotKind } from '../generated/snapshot_pb';
import type { Machine } from '../model/core';
import { mapped, replayed } from './errors';
import { namedRef, nonEmpty, optionalString, sourceId, u32, volumeMode } from './references';
import type { Transport } from './transport';

type Gate = (operation: string, capability: keyof HostCapabilities) => Promise<unknown>;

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
    volumeMode: volumeMode(options.volumeMode),
    kind: options.memory ? SnapshotKind.MEMORY : SnapshotKind.DISK,
  };
  // A host without the capability would ignore the kind and save memory.
  await gate('snapshot', options.memory ? 'memoryCheckpoint' : 'diskSnapshots');
  const deadline = Math.max(300000, request.timeoutMs + 30000);
  return replayed('snapshot', async () =>
    toSnapshot(
      await (
        await t.machines()
      ).call(MachinesService.method.createSnapshot, request, t.signal, deadline),
    ),
  );
}

async function listAll({ t }: Context): Promise<readonly Snapshot[]> {
  return mapped('listSnapshots', async () => {
    const items: Snapshot[] = [];
    const seen = new Set<string>();
    for (let pageToken = ''; ;) {
      const reply = await (
        await t.machines()
      ).call(MachinesService.method.listSnapshots, { pageToken }, t.signal, 5000);
      items.push(...reply.snapshots.map((value) => toSnapshot(value)));
      pageToken = reply.nextPageToken;
      if (pageToken === '') return Object.freeze(items);
      if (seen.has(pageToken)) throw new Error('Invalid Nestlet page token');
      seen.add(pageToken);
    }
  });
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
     * Saves a running machine's disk under a name and keeps the machine running. The snapshot
     * stays until it is removed. With `memory` it also saves the memory, for `restore`, and lives
     * for the host session only.
     */
    snapshot: (source: Machine | string, name: string, options: SnapshotOptions = {}) =>
      createSnapshot(cx, source, name, options),
    /** Lists the snapshots of the host, in id order. */
    listSnapshots: () => listAll(cx),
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
    /** Deletes the snapshot. Machines already started or restored from it keep running. */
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
    /**
     * Starts a new machine from the disk and memory of a snapshot taken with `memory`. Never falls
     * back to a cold boot.
     */
    restore: (snapshot: Snapshot | string, options: RestoreOptions = {}) =>
      restoreSnapshot(cx, snapshot, options),
  };
}
