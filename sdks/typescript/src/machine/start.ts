import { randomUUID } from 'node:crypto';
import type { HostCapabilities } from '../facade/capabilities';
import type { Image } from '../facade/image';
import type { MachineReply } from '../facade/machine';
import { toMachineReply } from '../facade/machine_wire';
import type { MachineBuilder } from './builder';
import type { MountOptions } from './options';
import { attachment, networkPlan } from './network';
import type { NetworkPlan } from './plans';
import type { RestoreReport } from '../facade/snapshot';
import { MachinesService } from '../generated/machines_pb';
import type { Machine } from '../model/core';
import { InvalidReferenceError, MachineConfigError, replayed } from './errors';
import { imageTarget, mebibytes, namedRef, optionalString } from './references';
import type { Transport } from './transport';

type Gate = (operation: string, capability: keyof HostCapabilities) => Promise<unknown>;
type Hooks = { adopt: (reply: MachineReply, report?: RestoreReport) => Machine };
interface Context {
  readonly t: Transport;
  readonly gate: Gate;
  readonly hooks: Hooks;
}

interface MountSpec {
  readonly volume: string;
  readonly volumeId: string;
  readonly path: string;
  readonly readOnly: boolean;
  readonly guestUid?: number;
  readonly guestGid?: number;
}

interface StartSpec {
  readonly system?: string;
  readonly cpus?: number;
  readonly memoryMiB?: number;
  readonly network?: NetworkPlan;
  readonly mounts: readonly MountSpec[];
  readonly image?: Image | string;
  readonly snapshot?: { readonly name: string; readonly id: string };
  readonly networkTimeoutMs?: number;
  readonly forward?: number;
}

type Next = (change: Partial<StartSpec>) => MachineBuilder;

const sized = 'must be an integer from 1 to 4294967295 when given; zero is rejected by the host';
const unsigned = 'must be a 32-bit unsigned integer';

function integer(field: string, value: unknown, reason: string): number {
  if (typeof value !== 'number' || !Number.isInteger(value) || value < 0 || value > 0xffff_ffff)
    throw new MachineConfigError(field, reason);
  return value;
}

function systemId(disk: Parameters<MachineBuilder['system']>[0]): string {
  const id = typeof disk === 'string' ? disk : disk?.kind === 'system-disk' ? disk.id : '';
  if (!id) throw new InvalidReferenceError('system', 'must be a SystemDisk or a disk id');
  return id;
}

/** Adds one more mount to those already given; the host validates paths and overlaps. */
function addMount(
  existing: readonly MountSpec[],
  volume: Parameters<MachineBuilder['mount']>[0],
  path: unknown,
  options: MountOptions = {},
): readonly MountSpec[] {
  const { name, id } = namedRef('volume', 'mount', volume);
  if (typeof path !== 'string') throw new MachineConfigError('mount', 'path must be a string');
  const { readOnly = false, guestUid, guestGid } = options;
  if (typeof readOnly !== 'boolean')
    throw new MachineConfigError('mount', 'readOnly must be a boolean');
  return [
    ...existing,
    {
      volume: name,
      volumeId: id,
      path,
      readOnly,
      ...(guestUid === undefined ? {} : { guestUid: integer('guestUid', guestUid, unsigned) }),
      ...(guestGid === undefined ? {} : { guestGid: integer('guestGid', guestGid, unsigned) }),
    },
  ];
}

/** One immutable setter per field; each returns a builder with the change applied. */
function setters(spec: StartSpec, next: Next): Omit<MachineBuilder, 'start'> {
  return {
    system: (disk) => next({ system: systemId(disk) }),
    cpus: (cpus) => next({ cpus: integer('cpus', cpus, sized) }),
    memoryMiB: (memoryMiB) => next({ memoryMiB: integer('memoryMiB', memoryMiB, sized) }),
    memory: (size) => next({ memoryMiB: mebibytes('memory', size) }),
    network: (plan) => next({ network: networkPlan(plan) }),
    mount: (volume, path, options) =>
      next({ mounts: addMount(spec.mounts, volume, path, options) }),
    image(image) {
      imageTarget('image', image);
      return next({ image });
    },
    snapshot: (snapshot) => next({ snapshot: namedRef('snapshot', 'snapshot', snapshot) }),
    networkTimeoutMs: (ms) => next({ networkTimeoutMs: integer('networkTimeoutMs', ms, unsigned) }),
    forward: (forward) => next({ forward: integer('forward', forward, unsigned) }),
  };
}

/** Sends what was set: the host refuses source combinations it does not allow. */
async function startMachine(
  { t, gate, hooks }: Context,
  name: string,
  spec: StartSpec,
): Promise<Machine> {
  const request = {
    requestId: randomUUID(),
    name,
    cpus: spec.cpus,
    memoryMib: spec.memoryMiB,
    ...attachment(spec.network),
    mounts: spec.mounts,
    networkTimeoutMs: spec.networkTimeoutMs ?? 0,
    guestTcpPort: spec.forward ?? 0,
    diskId: spec.system,
    snapshot: spec.snapshot?.name ?? '',
    snapshotId: spec.snapshot?.id ?? '',
  };
  const send = (body: object) =>
    replayed('start', async () =>
      hooks.adopt(
        toMachineReply(
          await (
            await t.machines()
          ).call(MachinesService.method.createMachine, body, t.signal, 180000),
        ),
      ),
    );
  if (spec.snapshot !== undefined) await gate('start', 'diskSnapshots');
  else if (spec.image === undefined) await gate('start', 'systemDisks');
  if (spec.image === undefined) return send(request);
  const image = imageTarget('image', spec.image);
  await gate('start', 'images');
  return send({ ...request, image });
}

/** The fluent builder of a machine start; mutating nothing, each setter returns a new builder. */
export function startBuilder(t: Transport, gate: Gate, hooks: Hooks) {
  const cx = { t, gate, hooks };
  return {
    /**
     * Boots a machine from a sealed disk, an image or a disk snapshot on a fresh private overlay. A repeated request_id with
     * identical input returns the original machine; with different input, ALREADY_EXISTS.
     */
    builder(name?: string): MachineBuilder {
      const nameValue = optionalString('name', name);
      const make = (spec: StartSpec): MachineBuilder => ({
        ...setters(spec, (change) => make({ ...spec, ...change })),
        start: () => startMachine(cx, nameValue, spec),
      });
      return make({ mounts: [] });
    },
  };
}
