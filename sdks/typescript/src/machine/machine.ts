import type {
  ForkOptions,
  HostCapabilities,
  Machine,
  MachineObserver,
  RestoreReport,
  Snapshot,
  SnapshotOptions,
} from '../model/core';
import type { Image, ImageOptions } from '../model/images';
import type { ProcessOptions } from '../model/process';
import type { MachineReply } from '../facade/machine';
import { machineCalls } from './calls';
import { tracked } from './observation';
import { ownerStream } from './owner';
import { spawnProcess } from './process';
import type { Transport } from './transport';
import { workloadCalls } from './workload';

const report = (restored: RestoreReport | undefined) =>
  restored
    ? {
        restored: Object.freeze({
          clockRefreshed: restored.clockRefreshed,
          sharedIdentity: Object.freeze([...restored.sharedIdentity]),
        }),
      }
    : {};

const identity = ({ name, imageDigest }: MachineReply) => ({
  ...(name ? { name } : {}),
  ...(imageDigest ? { imageDigest } : {}),
});

interface Ops {
  readonly lease?: boolean;
  readonly negotiate: () => Promise<HostCapabilities>;
  readonly fork: (source: Machine, options?: ForkOptions) => Promise<Machine>;
  readonly commit: (source: Machine, tag: string, options?: ImageOptions) => Promise<Image>;
  readonly snapshot: (
    source: Machine,
    name: string,
    options?: SnapshotOptions,
  ) => Promise<Snapshot>;
}

/**
 * A read-only view of a machine the client does not own: one `GetMachine`, no owner stream. The
 * client does not track it, so closing the client or the observer never changes the machine.
 */
export function openObserver(
  transport: Transport,
  id: string,
  negotiate: () => Promise<HostCapabilities>,
): Promise<MachineObserver> {
  const observe = (initial: MachineReply): MachineObserver => {
    const view = tracked(initial);
    return {
      id,
      ...identity(initial),
      get state() {
        return view.state;
      },
      get mounts() {
        return view.mounts;
      },
      get ip() {
        return view.network?.address;
      },
      get network() {
        return view.network;
      },
      get forward() {
        return view.forward;
      },
      refresh: () => machineCalls(transport, id, (reply) => view.adopt(reply), negotiate).refresh(),
      workload: () => workloadCalls(transport, id).workload(),
      spawn: (argv, options) => spawnProcess({ transport, id, negotiate }, argv, options),
    };
  };
  return new Promise((resolve, reject) => {
    // `refresh` hands over the reply only when the host answers; a failure rejects instead.
    machineCalls(transport, id, (reply) => resolve(observe(reply)), negotiate)
      .refresh()
      .catch(reject);
  });
}

/** The calls of a handle; `self` is the handle they pass on to operations that take one. */
function operations(
  calls: ReturnType<typeof machineCalls>,
  ops: Ops,
  self: () => Machine,
  lifecycle: { state(): string; released(): Promise<void> },
) {
  return {
    exec: (value, options) => calls.exec(value, options),
    files: calls.files,
    stop: () => calls.stop(),
    restart: (options) => calls.restart(options),
    fork: (options) => ops.fork(self(), options),
    snapshot: (name, options) => ops.snapshot(self(), name, options),
    commit: (tag, options) => ops.commit(self(), tag, options),
    seal: (diskId) => calls.seal(diskId),
    destroy: async () => {
      if (lifecycle.state() !== 'destroyed') await calls.destroy();
      await lifecycle.released();
    },
    [Symbol.asyncDispose]: () => self().destroy(),
  } satisfies Partial<Machine>;
}

/** `spawn` of a handle: the process runs in machine `id`. */
const spawner = (transport: Transport, id: string, negotiate: Ops['negotiate']) => ({
  spawn: (argv: readonly string[], options?: ProcessOptions) =>
    spawnProcess({ transport, id, negotiate }, argv, options),
  ...workloadCalls(transport, id),
});

function releaseOwner(cancel: () => void, onRelease: () => Promise<void> | void) {
  let task: Promise<void> | undefined;
  return {
    release: () => {
      if (task) return task;
      cancel();
      task = Promise.resolve(onRelease());
      // A server-side transition can release a handle without an awaiting destroy call.
      void task.catch(() => undefined);
      return task;
    },
    done: () => task ?? Promise.resolve(),
  };
}
export function machineHandle(
  transport: Transport,
  initial: MachineReply & { restored?: RestoreReport },
  onRelease: (machine: Machine) => Promise<void> | void,
  ops: Ops,
): Machine {
  const view = tracked(initial);
  const calls = machineCalls(transport, initial.id, (reply) => adopt(reply), ops.negotiate);
  const adopt = (done: MachineReply) => {
    view.adopt(done);
    if (view.state === 'destroyed') void owner.release();
  };
  const seen = (reply: MachineReply) =>
    reply.state === 'destroyed' ? adopt(reply) : view.observed(reply);
  const cancelOwner = ops.lease
    ? () => undefined
    : ownerStream(transport, initial.id, seen, () => calls.refresh());
  const owner = releaseOwner(cancelOwner, () => onRelease(result));
  const result: Machine = {
    id: initial.id,
    ...identity(initial),
    get state() {
      return view.state;
    },
    get mounts() {
      return view.mounts;
    },
    get ip() {
      return view.network?.address;
    },
    get network() {
      return view.network;
    },
    get forward() {
      return view.forward;
    },
    refresh: () => calls.refresh(),
    abandon: () => {
      void owner.release();
    },
    ...spawner(transport, initial.id, ops.negotiate),
    ...operations(calls, ops, () => result, {
      state: () => view.state,
      released: owner.done,
    }),
    ...report(initial.restored),
  };
  return result;
}
