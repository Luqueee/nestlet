import { randomUUID } from 'node:crypto';
import type { HostCapabilities } from '../facade/capabilities';
import type { Image } from '../facade/image';
import { toImage } from '../facade/image_wire';
import type { MachineReply } from '../facade/machine';
import { toMachineReply } from '../facade/machine_wire';
import type { ByteSize, ForkOptions, ImageOptions } from '../facade/machines';
import { parseSize } from '../facade/machines_size';
import { attachment } from '../facade/network_plan_wire';
import { networkPlan } from '../facade/network_planner';
import type { RestoreReport } from '../facade/snapshot';
import { MachinesService } from '../generated/machines_pb';
import type { Machine } from '../model/core';
import { MachineConfigError, mapped, replayed } from './errors';
import { nonEmpty, optionalString, sourceId, u32 } from './references';
import type { Transport } from './transport';

type Gate = (
  operation: string,
  capability: keyof HostCapabilities,
  refusal?: { readonly kind: 'unsupported-capability' },
) => Promise<unknown>;
type Hooks = { adopt: (reply: MachineReply, report?: RestoreReport) => Machine };
interface Context {
  readonly t: Transport;
  readonly gate: Gate;
  readonly hooks: Hooks;
}

function mebibytes(field: string, value: ByteSize): number {
  const mib = (parseSize(field, value) + 1048575n) / 1048576n;
  if (mib > 0xffff_ffffn) throw new MachineConfigError(field, 'is too large');
  return Number(mib);
}

/** The memory of a fork: `memory` or `memoryMiB`, never both. */
function memoryOf(options: ForkOptions): number {
  if (options.memory === undefined) return u32('memoryMiB', options.memoryMiB);
  if (options.memoryMiB !== undefined)
    throw new MachineConfigError('memory', 'cannot be combined with memoryMiB');
  return mebibytes('memory', options.memory);
}

async function listAll({ t }: Context): Promise<readonly MachineReply[]> {
  return mapped('listMachines', async () => {
    const items: MachineReply[] = [];
    const seen = new Set<string>();
    for (let pageToken = ''; ;) {
      const reply = await (
        await t.machines()
      ).call(MachinesService.method.listMachines, { pageToken }, t.signal, 5000);
      items.push(...reply.machines.map((value) => toMachineReply(value)));
      pageToken = reply.nextPageToken;
      if (pageToken === '') return Object.freeze(items);
      if (seen.has(pageToken)) throw new Error('Invalid Nestlet page token');
      seen.add(pageToken);
    }
  });
}

async function forkMachine(
  { t, gate, hooks }: Context,
  source: Machine | string,
  options: ForkOptions,
): Promise<Machine> {
  const sourceValue = sourceId(source);
  const plan = options.network === undefined ? undefined : networkPlan(options.network);
  const request = {
    requestId: randomUUID(),
    source: sourceValue,
    name: optionalString('name', options.name),
    cpus: u32('cpus', options.cpus),
    memoryMib: memoryOf(options),
    ...attachment(plan),
  };
  await gate('fork', 'liveDiskCapture');
  return replayed('fork', async () =>
    hooks.adopt(
      toMachineReply(
        await (
          await t.machines()
        ).call(MachinesService.method.forkMachine, request, t.signal, 400000),
      ),
    ),
  );
}

async function commit(
  { t, gate }: Context,
  machine: Machine | string,
  tag: string,
  options: ImageOptions,
): Promise<Image> {
  const request = { machineId: sourceId(machine), tag: nonEmpty('tag', tag) };
  const signal = options.signal ? AbortSignal.any([t.signal, options.signal]) : t.signal;
  await gate('commitMachine', 'commit', { kind: 'unsupported-capability' });
  return mapped('commitMachine', async () =>
    toImage(
      await (
        await t.machines()
      ).call(MachinesService.method.publishMachineImage, request, signal, 600000),
    ),
  );
}

/** The machines of the host: listing, forking and committing one to an image. */
export function inventoryOperations(t: Transport, gate: Gate, hooks: Hooks) {
  const cx = { t, gate, hooks };
  return {
    /** Lists the machines of the host, in machine_id order, one page at a time. */
    listMachines: () => listAll(cx),
    /**
     * Cold boots a new machine from a consistent view of a running machine's disk. Never copies
     * RAM or processes, never publishes a disk or snapshot, and leaves the source running.
     * Replay rules are those of CreateMachine.
     */
    fork: (source: Machine | string, options: ForkOptions = {}) => forkMachine(cx, source, options),
    /** Publishes the filesystem of a running image machine as a new local image. */
    commitMachine: (machine: Machine | string, tag: string, options: ImageOptions = {}) =>
      commit(cx, machine, tag, options),
  };
}
