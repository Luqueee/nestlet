/** The guest applies this configuration without DHCP. */
export interface StaticIpv4 {
  /** IPv4 address in CIDR form, a usable host address of its subnet (prefix 1..=30). */
  readonly address: string;
  /** IPv4 gateway, on the address's subnet and different from it. */
  readonly gateway: string;
  /** IPv4 resolvers, at most three. */
  readonly dns?: readonly string[];
}

/**
 * A network attachment plan from `Network`. Describes the attachment; nothing happens until
 * start, and the addressing is only requested: `Machine.network` reports what the guest confirmed.
 */
export type NetworkPlan =
  | { readonly kind: 'network-plan'; readonly mode: 'dhcp'; readonly bridge?: string }
  | {
      readonly kind: 'network-plan';
      readonly mode: 'static';
      readonly bridge?: string;
      readonly address: string;
      readonly gateway: string;
      readonly dns: readonly string[];
    }
  | { readonly kind: 'network-plan'; readonly mode: 'nat' };

/** A plan, or 'dhcp': the default bridge with DHCP, never NAT. */
export type NetworkInput = NetworkPlan | 'dhcp';
