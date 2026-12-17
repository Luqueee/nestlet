package nestlet

import "github.com/Luqueee/nestlet/sdks/go/src/plan"

type (
	// NetworkPlan describes how a machine attaches to a network. Make it with Bridge or NAT.
	NetworkPlan = plan.NetworkPlan
	// BridgePlans makes the plans of one bridge.
	BridgePlans = plan.BridgePlans
	// StaticIPv4 is the guest configuration applied without DHCP.
	StaticIPv4 = plan.StaticIPv4
)

// A NIC on an administrator-approved host bridge; see plan.Bridge.
func Bridge(bridge string) BridgePlans { return plan.Bridge(bridge) }

// Explicit user-mode NAT: the guest reaches the outside, nothing reaches the guest. It is
// never a fallback and is only offered when NegotiateCapabilities.nat_network is true.
func NAT() NetworkPlan { return plan.NAT() }

// checkedPlan is plan.Checked with the SDK's error for a plan that is not from Bridge or NAT.
func checkedPlan(p NetworkPlan) (NetworkPlan, error) {
	checked, ok := plan.Checked(p)
	if !ok {
		return NetworkPlan{}, &ConfigError{Field: "network", Problem: "must be a plan from Bridge or NAT"}
	}
	return checked, nil
}
