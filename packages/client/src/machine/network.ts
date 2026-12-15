import type { HostCapabilities } from '../model/core';
import type { NetworkInput, NetworkPlan } from '../model/network';
import { MachineConfigError, MachineError, failedPrecondition } from './errors';

const bridgeName = /^[A-Za-z0-9_.-]{1,15}$/;
const maxDns = 3;

function bridgeOf(name: unknown): string | undefined {
  if (name === undefined) return undefined;
  if (typeof name !== 'string' || !bridgeName.test(name))
    throw new MachineConfigError('network', 'bridge must be 1 to 15 characters of [A-Za-z0-9_.-]');
  return name;
}

/** A dotted-quad IPv4 address as an unsigned integer; no leading zeros. */
function ipv4(field: string, text: unknown): number {
  const octets = typeof text === 'string' ? text.split('.') : [];
  if (octets.length !== 4 || !octets.every((o) => /^(0|[1-9][0-9]{0,2})$/.test(o) && +o < 256))
    throw new MachineConfigError('network', `${field} must be an IPv4 address`);
  return octets.reduce((value, octet) => value * 256 + +octet, 0);
}

/** The subnet size and the address inside it; the address must be a host address of the subnet. */
function cidr(text: unknown): { ip: number; size: number } {
  const [host, prefixText, ...extra] = typeof text === 'string' ? text.split('/') : [];
  if (extra.length || prefixText === undefined || !/^[0-9]{1,2}$/.test(prefixText))
    throw new MachineConfigError('network', 'address must be an IPv4 CIDR like 192.168.50.10/24');
  const prefix = +prefixText;
  if (prefix < 1 || prefix > 30)
    throw new MachineConfigError('network', 'address prefix must be from 1 to 30');
  const ip = ipv4('address', host);
  const size = 2 ** (32 - prefix);
  if (ip % size === 0 || ip % size === size - 1)
    throw new MachineConfigError('network', 'address must be a host address of its subnet');
  return { ip, size };
}

function resolvers(dns: readonly unknown[]): readonly string[] {
  if (!Array.isArray(dns) || dns.length > maxDns)
    throw new MachineConfigError('network', `dns must be an array of at most ${maxDns} addresses`);
  const numbers = dns.map((entry) => ipv4('dns', entry));
  if (new Set(numbers).size !== numbers.length)
    throw new MachineConfigError('network', 'dns addresses must be distinct');
  return Object.freeze([...(dns as readonly string[])]);
}

function staticPlan(
  bridge: string | undefined,
  { address, gateway, dns = [] }: { address: string; gateway: string; dns?: readonly string[] },
): NetworkPlan {
  const { ip, size } = cidr(address);
  const gw = ipv4('gateway', gateway);
  if (Math.floor(gw / size) !== Math.floor(ip / size))
    throw new MachineConfigError('network', 'gateway must be on the address subnet');
  if (gw === ip) throw new MachineConfigError('network', 'gateway must differ from the address');
  return Object.freeze({
    kind: 'network-plan',
    mode: 'static',
    ...(bridge === undefined ? {} : { bridge }),
    address,
    gateway,
    dns: resolvers(dns),
  });
}

/**
 * Network plans. Addressing is requested at start and validated here and again by the host. No
 * plan is chosen by default: a machine without one has no network.
 */
export const Network = {
  /** NAT through the host, only where `negotiate().natNetwork` is true. */
  nat: (): NetworkPlan => Object.freeze({ kind: 'network-plan', mode: 'nat' }),
  /** Attaches to an approved bridge; no name means the host's default bridge. */
  bridge(name?: string): {
    dhcp(): NetworkPlan;
    static(options: { address: string; gateway: string; dns?: readonly string[] }): NetworkPlan;
  } {
    const bridge = bridgeOf(name);
    return {
      dhcp: () =>
        Object.freeze({
          kind: 'network-plan',
          mode: 'dhcp',
          ...(bridge === undefined ? {} : { bridge }),
        }),
      static: (options) => staticPlan(bridge, options),
    };
  },
};

/** Checks a plan or the `'dhcp'` shorthand, rebuilding it so a forged object cannot pass. */
export function networkPlan(input: NetworkInput): NetworkPlan {
  if (input === 'dhcp') return Network.bridge().dhcp();
  if (input?.kind === 'network-plan') {
    if (input.mode === 'nat') return Network.nat();
    if (input.mode === 'dhcp') return Network.bridge(input.bridge).dhcp();
    if (input.mode === 'static') return Network.bridge(input.bridge).static(input);
  }
  throw new MachineConfigError('network', "must be a plan from Network or 'dhcp'");
}

/** A plan the host does not offer fails before the request; a missing default bridge is the host's to report. */
export function requireNetwork(
  operation: string,
  plan: NetworkPlan | undefined,
  { bridgeNetwork, natNetwork }: HostCapabilities,
): void {
  if (plan && !(plan.mode === 'nat' ? natNetwork : bridgeNetwork))
    throw new MachineError(operation, failedPrecondition, { kind: 'unsupported-capability' });
}
