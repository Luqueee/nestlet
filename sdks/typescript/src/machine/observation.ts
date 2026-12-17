import type { MachineMount, MachineState } from '../model/core';
import type { MachineForward, MachineNetwork } from '../model/network';
import type { MachineReply } from '../facade/machine';

/** What a machine handle knows about its host machine: the last reply, never an older observation. */
export function tracked(initial: MachineReply) {
  let { state, mounts, forward } = initial;
  let network: MachineNetwork | undefined;
  // A reply that omits the network leaves it alone unless it answers a direct request about this
  // machine; an older observation never replaces a newer one, and a status without an observation
  // (no guest to ask now) replaces any.
  const take = (incoming: MachineNetwork | undefined, direct: boolean) => {
    if (
      incoming
        ? !network ||
          !incoming.observedAt ||
          !network.observedAt ||
          incoming.observedAt >= network.observedAt
        : direct
    )
      network = incoming;
    // A machine that is not running has no guest to ask.
    if (state !== 'running' && network?.state === 'configured') {
      const { address: _a, prefix: _p, gateway: _g, ...rest } = network;
      network = Object.freeze({ ...rest, state: 'unknown', dns: Object.freeze([]) });
    }
  };
  take(initial.network, true);
  return {
    get state(): MachineState {
      return state;
    },
    get mounts(): readonly MachineMount[] {
      return mounts;
    },
    get network() {
      return network;
    },
    /** Where the host published the forward; only while the machine is running, as last said. */
    get forward(): MachineForward | undefined {
      return state === 'running' ? forward : undefined;
    },
    /** The answer to a request about this machine. */
    adopt(reply: MachineReply) {
      ({ state, mounts, forward } = reply);
      take(reply.network, true);
    },
    /** A message of the owner stream: carries the observation only. */
    observed(reply: MachineReply) {
      take(reply.network, false);
    },
  };
}
