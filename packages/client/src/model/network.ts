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

/** `configuring`: no address yet. `lost`: it had one and lost it. `unknown`: the guest cannot be asked. */
export type NetworkState = 'configuring' | 'configured' | 'lost' | 'unknown';

/**
 * The latest guest observation of a machine's network. Address, prefix, gateway and DNS are set
 * only when `state` is `configured`; in every other state they are absent, never the old values.
 * A confirmed address says nothing about whether a service on it is ready.
 */
export interface MachineNetwork {
  readonly state: NetworkState;
  /** The mode requested. */
  readonly mode: 'dhcp' | 'static' | 'nat';
  /** IPv4 without prefix. */
  readonly address?: string;
  readonly prefix?: number;
  readonly gateway?: string;
  readonly dns: readonly string[];
  /** The MAC of the guest NIC. */
  readonly mac: string;
  /** Why the state is not `configured`, when the host says. */
  readonly detail?: string;
  /** When the host last heard from the guest. */
  readonly observedAt: Date;
}
