import { MachineConfigError } from './errors';
import type { NetworkInput, NetworkPlan, StaticIpv4 } from './plans';

const strings = (list: unknown): list is readonly string[] =>
  Array.isArray(list) && list.every((entry) => typeof entry === 'string');

const bad = (reason: string) => new MachineConfigError('network', reason);

function staticPlan(
  bridge: string | undefined,
  { address, gateway, dns = [] }: StaticIpv4,
): NetworkPlan {
  if (typeof address !== 'string' || typeof gateway !== 'string')
    throw bad('address and gateway must be strings');
  if (!strings(dns)) throw bad('dns must be an array of strings');
  return Object.freeze({
    kind: 'network-plan',
    mode: 'static',
    ...(bridge === undefined ? {} : { bridge }),
    address,
    gateway,
    dns: Object.freeze([...dns]),
  });
}

/**
 * Network plans. Addressing is requested at start and validated by the host. No plan is chosen
 * by default: a machine without one has no network.
 */
export const Network = {
  /**
   * A NIC on an administrator-approved host bridge. The host creates one TAP per running
   * machine, enslaves it to the bridge and never creates the bridge or touches its uplink.
   */
  bridge(name?: string): { dhcp(): NetworkPlan; static(options: StaticIpv4): NetworkPlan } {
    if (name !== undefined && typeof name !== 'string') throw bad('bridge must be a string');
    return {
      dhcp: () =>
        Object.freeze({
          kind: 'network-plan',
          mode: 'dhcp',
          ...(name === undefined ? {} : { bridge: name }),
        }),
      static: (options) => staticPlan(name, options),
    };
  },
  /**
   * Explicit user-mode NAT: the guest reaches the outside, nothing reaches the guest. It is
   * never a fallback and is only offered when NegotiateCapabilities.nat_network is true.
   */
  nat: (): NetworkPlan => Object.freeze({ kind: 'network-plan', mode: 'nat' }),
};

/** Checks a plan or its shorthand, rebuilding it so a forged object cannot pass. */
export function networkPlan(input: NetworkInput): NetworkPlan {
  if (input === 'dhcp') return Network.bridge().dhcp();
  if (input?.kind === 'network-plan') {
    if (input.mode === 'dhcp') return Network.bridge(input.bridge).dhcp();
    if (input.mode === 'static') return Network.bridge(input.bridge).static(input);
    if (input.mode === 'nat') return Network.nat();
  }
  throw bad("must be a plan from Network or 'dhcp'");
}

/** The attachment fields of a request, as the wire message takes them. */
interface Attachment {
  readonly network?: {
    readonly bridge: string;
    readonly addressing:
      | { readonly case: 'dhcp'; readonly value: Record<string, never> }
      | {
          readonly case: 'staticIpv4';
          readonly value: { address: string; gateway: string; dns: string[] };
        };
  };
  readonly nat?: Record<string, never>;
}

/** The attachment fields of a request: what the plan asks for. */
export function attachment(plan: NetworkPlan | undefined): Attachment {
  if (plan === undefined) return {};
  if (plan.mode === 'nat') return { nat: {} };
  return {
    network: {
      bridge: plan.bridge ?? '',
      addressing:
        plan.mode === 'dhcp'
          ? { case: 'dhcp', value: {} }
          : {
              case: 'staticIpv4',
              value: { address: plan.address, gateway: plan.gateway, dns: [...plan.dns] },
            },
    },
  };
}
