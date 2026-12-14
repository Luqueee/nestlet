import { status } from '@grpc/grpc-js';
import { MachineState } from '../dist/generated/machines_pb.js';
import { Fail, mib, stored, volumeReply, wire } from './machines-host.mjs';

/** @import { Handlers } from './machines-host.mjs' */

/** @param {bigint} maxBytes @param {bigint} quotaBytes */
function volumeStore(maxBytes, quotaBytes) {
  /** @type {Map<string, { sizeBytes: bigint, owner?: string }>} */
  const volumes = new Map();
  const get = (/** @type {string} */ name) => {
    const found = volumes.get(name);
    if (!found) throw new Fail(status.NOT_FOUND);
    return found;
  };
  const view = (/** @type {string} */ name) => {
    const { sizeBytes, owner } = get(name);
    return volumeReply(name, sizeBytes, owner !== undefined);
  };
  return {
    view,
    create(/** @type {string} */ name, /** @type {bigint} */ sizeBytes) {
      if (volumes.has(name)) throw new Fail(status.ALREADY_EXISTS);
      const total = [...volumes.values()].reduce((sum, v) => sum + v.sizeBytes, 0n);
      if (sizeBytes > maxBytes || total + sizeBytes > quotaBytes)
        throw new Fail(status.RESOURCE_EXHAUSTED);
      volumes.set(name, { sizeBytes });
      return view(name);
    },
    remove(/** @type {string} */ name) {
      const reply = view(name);
      if (reply.mounted) throw new Fail(status.FAILED_PRECONDITION, `volume in use: ${name}`);
      volumes.delete(name);
      return reply;
    },
    claim(/** @type {string} */ name, /** @type {string} */ owner) {
      const volume = get(name);
      if (volume.owner !== undefined)
        throw new Fail(status.FAILED_PRECONDITION, `volume in use: ${name}`);
      volume.owner = owner;
    },
    /** All or none. */
    claimAll(/** @type {string} */ owner, /** @type {string[]} */ names) {
      try {
        for (const name of names) this.claim(name, owner);
      } catch (error) {
        this.release(owner);
        throw error;
      }
    },
    release(/** @type {string} */ owner) {
      for (const volume of volumes.values()) if (volume.owner === owner) delete volume.owner;
    },
  };
}

/**
 * In-memory volumes with the host's ownership rules, plus machines that own them while running.
 * Pass the result to `fakeHost`; machine ids are `m-1`, `m-2`, ...
 * @param {{ maxBytes?: bigint, quotaBytes?: bigint }} [limits]
 * @returns {Partial<Handlers>}
 */
export function volumeHandlers({ maxBytes = 128n * mib, quotaBytes = 192n * mib } = {}) {
  const store = volumeStore(maxBytes, quotaBytes);
  /** @type {Map<string, { volume: string, path: string }[]>} */
  const mounts = new Map();
  let count = 0;
  const release = (/** @type {string} */ id) => {
    store.release(id);
    mounts.delete(id);
  };
  const machine = (
    /** @type {string} */ id,
    /** @type {MachineState} */ state,
    stopping = false,
  ) => {
    if (stopping) release(id);
    return { ...wire(id, state), mounts: mounts.get(id) ?? [] };
  };
  const guarded = (/** @type {string} */ source) => {
    if (mounts.get(source)?.length)
      throw new Fail(status.FAILED_PRECONDITION, 'unsupported with volumes: secret');
  };
  return {
    createVolume: (r) => store.create(r.name, r.sizeBytes),
    openVolume: (r) => store.view(r.name),
    removeVolume: (r) => store.remove(r.name),
    start(r) {
      const id = `m-${count + 1}`;
      store.claimAll(
        id,
        r.mounts.map((m) => m.volume),
      );
      count += 1;
      mounts.set(
        id,
        r.mounts.map((m) => ({ volume: m.volume, path: m.path })),
      );
      return machine(id, MachineState.RUNNING);
    },
    stop: (r) => machine(r.machineId, MachineState.STOPPED, true),
    destroy: (r) => machine(r.machineId, MachineState.DESTROYED, true),
    snapshot(r) {
      guarded(r.source);
      return stored(r.name, r.source);
    },
    fork(r) {
      guarded(r.source);
      return wire('m-fork', MachineState.RUNNING, r.name);
    },
  };
}
