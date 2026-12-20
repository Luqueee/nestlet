import { status } from '@grpc/grpc-js';
import { MachineState, VolumeCheckpointMode } from '../../dist/generated/machines_pb.js';
import { Fail, stored, volumeReply, wire } from './machines-host.mjs';

/** @import { Handlers } from './machines-host.mjs' */

/** @typedef {{ id: string, path: string, users: Set<string> }} Registered */

const inUse = (/** @type {string} */ name) =>
  new Fail(status.FAILED_PRECONDITION, `volume in use: ${name}`, 'volume_in_use', { volume: name });
const unchosen = new Fail(status.INVALID_ARGUMENT, 'volume mode required', 'invalid_argument');

/** A non-empty id must be the one issued to the volume now called `name`. @param {Map<string, Registered>} volumes */
function found(volumes, /** @type {string} */ name, /** @type {string} */ id) {
  const volume = volumes.get(name);
  if (!volume || (id && id !== volume.id)) throw new Fail(status.NOT_FOUND, 'handle is stale');
  return volume;
}

function volumeStore() {
  /** @type {Map<string, Registered>} */
  const volumes = new Map();
  let issued = 0;
  const view = (/** @type {string} */ name, id = '') => {
    const { path, users, id: issuedId } = found(volumes, name, id);
    return volumeReply(name, path, users.size > 0, issuedId);
  };
  return {
    view,
    create(/** @type {string} */ name, /** @type {string | undefined} */ path) {
      if (volumes.has(name)) throw new Fail(status.ALREADY_EXISTS);
      issued += 1;
      volumes.set(name, {
        id: `vol-${issued}`,
        path: path ?? `/srv/nestlet/volumes/${name}-${issued}`,
        users: new Set(),
      });
      return view(name);
    },
    remove(/** @type {string} */ name, id = '') {
      const reply = view(name, id);
      if (reply.mounted) throw inUse(name);
      volumes.delete(name);
      return reply;
    },
    /** Any number of machines may use one volume. */
    use(/** @type {string} */ name, /** @type {string} */ machine, id = '') {
      found(volumes, name, id).users.add(machine);
    },
    release(/** @type {string} */ machine) {
      for (const volume of volumes.values()) volume.users.delete(machine);
    },
  };
}

const reported = (/** @type {import('../../dist/generated/machines_pb.js').Mount} */ m) => ({
  volume: m.volume,
  path: m.path,
  readOnly: m.readOnly,
  guestUid: m.guestUid,
  guestGid: m.guestGid,
});

/**
 * In-memory directory volumes, plus machines that mount them while running. Pass the result to
 * `fakeHost`; machine ids are `m-1`, `m-2`, ...
 * @returns {Partial<Handlers>}
 */
export function volumeHandlers() {
  const store = volumeStore();
  /** @type {Map<string, object[]>} */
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
  const chosen = (/** @type {string} */ source, /** @type {VolumeCheckpointMode} */ mode) => {
    if (mounts.get(source)?.length && mode === VolumeCheckpointMode.UNSPECIFIED) throw unchosen;
  };
  return {
    createVolume: (r) => store.create(r.name, r.path),
    openVolume: (r) => store.view(r.name, r.id),
    removeVolume: (r) => store.remove(r.name, r.id),
    start(r) {
      count += 1;
      const id = `m-${count}`;
      for (const { volume, volumeId } of r.mounts) store.use(volume, id, volumeId);
      mounts.set(id, r.mounts.map(reported));
      return machine(id, MachineState.RUNNING);
    },
    stop: (r) => machine(r.machineId, MachineState.STOPPED, true),
    destroy: (r) => machine(r.machineId, MachineState.DESTROYED, true),
    snapshot(r) {
      chosen(r.source, r.volumeMode);
      return stored(r.name, r.source);
    },
    fork(r) {
      chosen(r.source, r.volumeMode);
      return wire('m-fork', MachineState.RUNNING, r.name);
    },
  };
}
