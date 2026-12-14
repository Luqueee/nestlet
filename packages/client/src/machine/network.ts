import type { NetworkPlan } from '../model.js';
import { MachineConfigError } from './errors.js';

/** Network plans. The host validates the bridge against its approved list at start. */
export const Network = {
  bridge(name: string): { dhcp(): NetworkPlan } {
    if (typeof name !== 'string' || !name)
      throw new MachineConfigError('network', 'bridge name must be a non-empty string');
    return {
      dhcp: () => Object.freeze({ kind: 'network-plan', bridge: name, addressing: 'dhcp' }),
    };
  },
};
