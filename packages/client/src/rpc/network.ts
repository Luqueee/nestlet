import type { MessageInitShape } from '@bufbuild/protobuf';
import type { StartRequestSchema } from '../generated/machines_pb';
import type { NetworkPlan } from '../model/network';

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
