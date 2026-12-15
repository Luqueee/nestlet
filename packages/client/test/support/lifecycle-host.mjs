import { status } from '@grpc/grpc-js';
import { MachineState } from '../../dist/generated/machines_pb.js';
import { Fail, wire } from './machines-host.mjs';

/**
 * Handlers that track state like the host: only a stopped machine restarts, one that had a
 * network or mounts never does. `boots` fails the next restarts with the given codes first.
 * @param {import('@grpc/grpc-js').status[]} [boots]
 * @returns {Partial<import('./machines-host.mjs').Handlers>}
 */
export function lifecycleHandlers(boots = []) {
  /** @type {Map<string, { state: MachineState, kept: boolean, name: string }>} */
  const machines = new Map();
  const known = (/** @type {string} */ id) => {
    const m = machines.get(id);
    if (!m) throw new Fail(status.NOT_FOUND, 'unknown');
    return m;
  };
  return {
    start: (r) => {
      const id = `m-${machines.size + 1}`;
      const kept = !r.network && !r.nat && r.mounts.length === 0;
      machines.set(id, { state: MachineState.RUNNING, kept, name: r.name });
      return wire(id, MachineState.RUNNING, r.name);
    },
    stop: (r) => {
      known(r.machineId).state = MachineState.STOPPED;
      return wire(r.machineId, MachineState.STOPPED);
    },
    restart: (r) => {
      const m = known(r.machineId);
      if (m.state !== MachineState.STOPPED)
        throw new Fail(status.FAILED_PRECONDITION, 'machine is RUNNING');
      if (!m.kept)
        throw new Fail(
          status.FAILED_PRECONDITION,
          'a machine that had a network or a volume cannot restart: m-1',
        );
      const failure = boots.shift();
      if (failure !== undefined) throw new Fail(failure);
      m.state = MachineState.RUNNING;
      return wire(r.machineId, MachineState.RUNNING, m.name);
    },
  };
}
