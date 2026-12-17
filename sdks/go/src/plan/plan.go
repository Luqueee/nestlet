// Package plan is the network plan layer of the SDK: how a machine attaches to a network.
// Package nestlet re-exports it, which is where applications should use it from.
package plan

import "github.com/Luqueee/nestlet/sdks/go/wire"

// NetworkPlan describes how a machine attaches to a network. Make it with Bridge or NAT; nothing
// happens until the machine starts, and the addressing is only requested: the machine's
// network reports what the guest confirmed.
type NetworkPlan struct {
	// Mode is "dhcp", "static" or "nat".
	Mode string
	// One of the bridges NegotiateCapabilities reports. Empty selects NegotiateCapabilities.default_bridge; with no
	// default bridge the start fails with FAILED_PRECONDITION before any TAP exists.
	Bridge string
	// IPv4 address in CIDR form, a usable host address of its subnet (prefix 1..=30).
	Address string
	// IPv4 gateway, on the address's subnet and different from it.
	Gateway string
	// IPv4 resolvers, at most three.
	DNS []string
}

// BridgePlans makes the plans of one bridge; the host checks the addresses and the bridge name.
type BridgePlans struct {
	bridge string
}

// A NIC on an administrator-approved host bridge. The host creates one TAP per running
// machine, enslaves it to the bridge and never creates the bridge or touches its uplink.
func Bridge(bridge string) BridgePlans {
	return BridgePlans{bridge: bridge}
}

// The guest acquires and renews its address from the DHCP service already on the bridge.
func (p BridgePlans) DHCP() (NetworkPlan, error) {
	return NetworkPlan{Mode: "dhcp", Bridge: p.bridge}, nil
}

// The guest applies this configuration without DHCP.
type StaticIPv4 struct {
	// IPv4 address in CIDR form, a usable host address of its subnet (prefix 1..=30).
	Address string
	// IPv4 gateway, on the address's subnet and different from it.
	Gateway string
	// IPv4 resolvers, at most three.
	DNS []string
}

// The guest applies this configuration without DHCP.
func (p BridgePlans) Static(o StaticIPv4) (NetworkPlan, error) {
	return NetworkPlan{
		Mode:    "static",
		Bridge:  p.bridge,
		Address: o.Address,
		Gateway: o.Gateway,
		DNS:     append([]string(nil), o.DNS...),
	}, nil
}

// Explicit user-mode NAT: the guest reaches the outside, nothing reaches the guest. It is
// never a fallback and is only offered when NegotiateCapabilities.nat_network is true.
func NAT() NetworkPlan {
	return NetworkPlan{Mode: "nat"}
}

// Checked rebuilds the plan through its constructor, so a plan made by hand has the same shape;
// the host validates addresses, gateway, resolvers and bridge name. It is false when the plan's
// mode is not one of the constructors'.
func Checked(p NetworkPlan) (NetworkPlan, bool) {
	switch p.Mode {
	case "dhcp":
		checked, _ := Bridge(p.Bridge).DHCP()
		return checked, true
	case "static":
		checked, _ := Bridge(p.Bridge).Static(StaticIPv4{Address: p.Address, Gateway: p.Gateway, DNS: p.DNS})
		return checked, true
	case "nat":
		return NAT(), true
	}
	return NetworkPlan{}, false
}

// Attachment is what the plan asks for, as the attachment fields of a request.
func Attachment(plan *NetworkPlan) (*wire.BridgeNetwork, *wire.NatNetwork) {
	switch {
	case plan == nil:
		return nil, nil
	case plan.Mode == "nat":
		return nil, &wire.NatNetwork{}
	}
	message := &wire.BridgeNetwork{Bridge: plan.Bridge}
	if plan.Mode == "dhcp" {
		message.Addressing = &wire.BridgeNetwork_Dhcp{Dhcp: &wire.DhcpAddressing{}}
		return message, nil
	}
	message.Addressing = &wire.BridgeNetwork_StaticIpv4{StaticIpv4: &wire.StaticIpv4{Address: plan.Address, Gateway: plan.Gateway, Dns: plan.DNS}}
	return message, nil
}
