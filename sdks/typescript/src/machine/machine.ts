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
import type { MachineReply } from '../facade/machine';
import { machineCalls } from '../facade/machines_ops';
import { tracked } from './observation';
import { ownerStream } from './owner';
import type { Transport } from './transport';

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
      refresh: () => machineCalls(transport, id, (reply) => view.adopt(reply), negotiate).refresh(),
    };
  };
  return new Promise((resolve, reject) => {
    // `refresh` hands over the reply only when the host answers; a failure rejects instead.
    machineCalls(transport, id, (reply) => resolve(observe(reply)), negotiate)
      .refresh()
      .catch(reject);
  });
}

export function machineHandle(
  transport: Transport,
  initial: MachineReply & { restored?: RestoreReport },
  onRelease: (machine: Machine) => void,
  ops: Ops,
): Machine {
  const view = tracked(initial);
  const calls = machineCalls(transport, initial.id, (reply) => adopt(reply), ops.negotiate);
  const adopt = (done: MachineReply) => {
    view.adopt(done);
    if (view.state === 'destroyed') release();
  };
  const seen = (reply: MachineReply) =>
    reply.state === 'destroyed' ? adopt(reply) : view.observed(reply);
  const cancelOwner = ownerStream(transport, initial.id, seen, () => calls.refresh());
  const release = () => {
    cancelOwner();
    onRelease(result);
  };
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
    refresh: () => calls.refresh(),
    abandon: release,
    exec: (value, options) => calls.exec(value, options),
    files: calls.files,
    stop: () => calls.stop(),
    restart: (options) => calls.restart(options),
    fork: (options) => ops.fork(result, options),
    snapshot: (name, options) => ops.snapshot(result, name, options),
    commit: (tag, options) => ops.commit(result, tag, options),
    ...report(initial.restored),
    seal: (diskId) => calls.seal(diskId),
    destroy: () => (view.state === 'destroyed' ? Promise.resolve() : calls.destroy()),
    [Symbol.asyncDispose]: () => result.destroy(),
  };
  return result;
}
