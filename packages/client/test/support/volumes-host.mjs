import { status } from '@grpc/grpc-js';
import { MachineState } from '../../dist/generated/machines_pb.js';
import { Fail, mib, stored, volumeReply, wire } from './machines-host.mjs';

/** @import { Handlers } from './machines-host.mjs' */

/** A non-empty id must be the one issued to the volume now called `name`. @param {Map<string, { id: string, sizeBytes: bigint, owner?: string }>} volumes @param {string} name @param {string} id */
function found(volumes, name, id) {
  const volume = volumes.get(name);
  if (!volume || (id && id !== volume.id)) throw new Fail(status.NOT_FOUND, 'handle is stale');
  return volume;
}

const withVolumes = new Fail(status.FAILED_PRECONDITION, 'secret', 'unsupported_with_volumes');
const inUse = (/** @type {string} */ name) =>
  new Fail(status.FAILED_PRECONDITION, `volume in use: ${name}`, 'volume_in_use', { volume: name });

/** @param {bigint} maxBytes @param {bigint} quotaBytes */
function volumeStore(maxBytes, quotaBytes) {
  /** @type {Map<string, { id: string, sizeBytes: bigint, owner?: string }>} */
  const volumes = new Map();
  let issued = 0;
  const get = (/** @type {string} */ name, id = '') => found(volumes, name, id);
  const view = (/** @type {string} */ name, id = '') => {
    const { sizeBytes, owner, id: issuedId } = get(name, id);
    return volumeReply(name, sizeBytes, owner !== undefined, issuedId);
  };
  return {
    view,
    create(/** @type {string} */ name, /** @type {bigint} */ sizeBytes) {
      if (volumes.has(name)) throw new Fail(status.ALREADY_EXISTS);
      const total = [...volumes.values()].reduce((sum, v) => sum + v.sizeBytes, 0n);
      if (sizeBytes > maxBytes || total + sizeBytes > quotaBytes)
        throw new Fail(status.RESOURCE_EXHAUSTED);
      issued += 1;
      volumes.set(name, { id: `vol-${issued}`, sizeBytes });
      return view(name);
    },
    remove(/** @type {string} */ name, id = '') {
      const reply = view(name, id);
      if (reply.mounted) throw inUse(name);
      volumes.delete(name);
      return reply;
    },
    claim(/** @type {string} */ name, /** @type {string} */ owner, id = '') {
      const volume = get(name, id);
      if (volume.owner !== undefined) throw inUse(name);
      volume.owner = owner;
    },
    /** All or none. */
    claimAll(
      /** @type {string} */ owner,
      /** @type {{ volume: string, volumeId: string }[]} */ all,
    ) {
      try {
        for (const { volume, volumeId } of all) this.claim(volume, owner, volumeId);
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
    if (mounts.get(source)?.length) throw withVolumes;
  };
  return {
    createVolume: (r) => store.create(r.name, r.sizeBytes),
    openVolume: (r) => store.view(r.name, r.id),
    removeVolume: (r) => store.remove(r.name, r.id),
    start(r) {
      const id = `m-${count + 1}`;
      store.claimAll(id, r.mounts);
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
