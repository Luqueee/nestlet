import type { MessageInitShape } from '@bufbuild/protobuf';
import {
  NetworkStatus_State,
  type NetworkStatus,
  type StartRequestSchema,
} from '../generated/machines_pb';
import type { MachineNetwork, NetworkPlan } from '../model/network';

/** The `network` or `nat` fields of a start or fork request. */
export function attachment(
  plan: NetworkPlan | undefined,
): Pick<MessageInitShape<typeof StartRequestSchema>, 'network' | 'nat'> {
  if (plan === undefined) return {};
  if (plan.mode === 'nat') return { nat: {} };
  return {
    network: {
      bridge: plan.bridge ?? '',
      addressing:
        plan.mode === 'dhcp'
          ? { case: 'dhcp' as const, value: {} }
          : {
              case: 'staticIpv4' as const,
              value: { address: plan.address, gateway: plan.gateway, dns: [...plan.dns] },
            },
    },
  };
}

const states = new Map<NetworkStatus_State, MachineNetwork['state']>([
  [NetworkStatus_State.CONFIGURING, 'configuring'],
  [NetworkStatus_State.CONFIGURED, 'configured'],
  [NetworkStatus_State.LOST, 'lost'],
  [NetworkStatus_State.UNKNOWN, 'unknown'],
]);
const modes: readonly MachineNetwork['mode'][] = ['dhcp', 'static', 'nat'];

function common(value: NetworkStatus) {
  const state = states.get(value.state);
  const mode = modes.find((candidate) => candidate === value.mode);
  if (!state || !mode || !value.mac) throw new Error('Invalid Nestlet machine network');
  return {
    state,
    mode,
    mac: value.mac,
    ...(value.detail ? { detail: value.detail } : {}),
    observedAt: new Date(Number(value.observedUnixMs)),
  };
}

/** Address, prefix, gateway and resolvers are kept only for a confirmed configuration. */
export function observedNetwork(value: NetworkStatus): MachineNetwork {
  const base = common(value);
  if (base.state !== 'configured' || !value.address)
    // CONFIGURED without an address is not a confirmation.
    return Object.freeze({
      ...base,
      state: base.state === 'configured' ? 'unknown' : base.state,
      dns: Object.freeze([]),
    });
  return Object.freeze({
    ...base,
    address: value.address,
    ...(value.prefix ? { prefix: value.prefix } : {}),
    ...(value.gateway ? { gateway: value.gateway } : {}),
    dns: Object.freeze([...value.dns]),
  });
}
