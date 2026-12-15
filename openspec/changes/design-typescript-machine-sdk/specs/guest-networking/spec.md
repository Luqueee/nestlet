# Spec Delta

## ADDED Requirements

### Requirement: Explicit machine network selection
Machine creation SHALL default to disconnected, retain explicit user-mode NAT and allow a host-approved existing bridge only on capable configurations. `network('dhcp')` SHALL select the configured default bridge with DHCP, never NAT. `Network.bridge(name)` SHALL require exactly one of DHCP or static IPv4. The host SHALL NOT create bridges, move host addresses or modify uplinks. LAN access SHALL require explicit host authorization independently of caller input.

#### Scenario: Missing default bridge
- **WHEN** a caller requests DHCP without a default bridge configured
- **THEN** start fails before creating a TAP device and does not fall back to another network

#### Scenario: Unauthorized bridge
- **WHEN** the named bridge is not allowed or the backend cannot attach it
- **THEN** the host reports the reason without changing the host network

### Requirement: Guest-confirmed LAN addressing
The runtime SHALL assign a distinct MAC per machine, stable across its restarts, and a dedicated TAP per active attachment. The guest SHALL acquire and renew DHCP leases or apply validated static IPv4 CIDR, gateway and resolver addresses. The SDK SHALL expose the observed address via `vm.ip` and effective mode, prefix, gateway, DNS and MAC via `vm.network`. It SHALL report address loss or change without returning stale data. Configuration success SHALL NOT imply service readiness.

#### Scenario: DHCP assignment changes
- **WHEN** the guest reports an initial lease and later a replacement address
- **THEN** start waits for the initial configuration and subsequent observation returns the replacement address

#### Scenario: Static configuration
- **WHEN** a caller supplies a usable LAN address, on-link gateway and DNS servers
- **THEN** the guest confirms the requested address, route and resolvers without starting DHCP or using the NAT resolver

#### Scenario: Invalid or conflicting address
- **WHEN** a request mixes modes, has an invalid prefix or off-link gateway, or conflicts with an existing reservation on that bridge
- **THEN** the host rejects it before attachment and preserves other machines' reservations

#### Scenario: Timeout or stop
- **WHEN** DHCP times out, the guest detects a duplicate address, or a running machine stops
- **THEN** the runtime bounds setup and teardown, releases only that attachment's resources after confirmed termination and reports any unconfirmed cleanup without claiming the address is available

### Requirement: Attach to an existing DHCP network
`Network.bridge(name).dhcp()` SHALL attach the machine to an administrator-approved bridge with a unique locally administered MAC. The guest SHALL obtain its address through the DHCP service already on that network. The host SHALL NOT create a DHCP server, change reservations or other hosts' configuration, expose host ports or require a physical LAN uplink.
#### Scenario: Reachable peers
- **WHEN** two machines attached to the same bridge obtain addresses
- **THEN** they can exchange traffic both ways with their original source addresses visible, and a host on that bridge can reach each directly

#### Scenario: No lease
- **WHEN** DHCP supplies no address within the bound
- **THEN** setup fails without substituting a static address, port forward or another network

#### Scenario: Duplicate MAC
- **WHEN** a machine requests a MAC that another running Nestlet machine already holds
- **THEN** the host refuses the second attachment without evicting the owner
