import type { MachineNetwork, NetworkState } from '../facade/network';

export type { MachineNetwork, NetworkState };

/** Static IPv4 settings requested for a bridge attachment. */
export interface StaticIpv4 {
  /** IPv4 CIDR of the machine, such as `192.168.50.10/24`: a host address, prefix 1 to 30. */
  readonly address: string;
  /** On the same subnet as `address` and not equal to it. */
  readonly gateway: string;
  /** Up to 3 distinct IPv4 resolvers. */
  readonly dns?: readonly string[];
}

/**
 * A network attachment plan from `Network`. Describes the attachment; nothing happens until
 * start, and the addressing is only requested: `Machine.network` reports what the guest confirmed.
 */
export type NetworkPlan =
  | { readonly kind: 'network-plan'; readonly mode: 'nat' }
  | {
      readonly kind: 'network-plan';
      readonly mode: 'dhcp';
      /** Absent: the host's default bridge. */
      readonly bridge?: string;
    }
  | {
      readonly kind: 'network-plan';
      readonly mode: 'static';
      readonly bridge?: string;
      readonly address: string;
      readonly gateway: string;
      readonly dns: readonly string[];
    };

/** A plan, or `'dhcp'`: the default bridge with DHCP, never NAT. */
export type NetworkInput = NetworkPlan | 'dhcp';
