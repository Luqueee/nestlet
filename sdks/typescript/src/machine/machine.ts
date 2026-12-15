import type {
  ForkOptions,
  HostCapabilities,
  Machine,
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

export function machineHandle(
  transport: Transport,
  initial: MachineReply & { restored?: RestoreReport },
  onDestroyed: (machine: Machine) => void,
  ops: Ops,
): Machine {
  const { id } = initial;
  const view = tracked(initial);
  const calls = machineCalls(transport, id, (reply) => adopt(reply), ops.negotiate);
  const adopt = (done: MachineReply) => {
    view.adopt(done);
    if (view.state !== 'destroyed') return;
    cancelOwner();
    onDestroyed(result);
  };
  const seen = (reply: MachineReply) =>
    reply.state === 'destroyed' ? adopt(reply) : view.observed(reply);
  const cancelOwner = ownerStream(transport, id, seen, () => calls.refresh());
  const result: Machine = {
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
    refresh: () => calls.refresh(),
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
