## MODIFIED Requirements

### Requirement: Explicit machine network selection
Machine creation SHALL default to disconnected, retain explicit user-mode NAT and allow a host-approved existing bridge only on capable configurations. `network('dhcp')` SHALL select the configured default bridge with DHCP, never NAT. `Network.bridge(name)` SHALL require exactly one of DHCP or static IPv4. The host SHALL NOT create bridges, move host addresses or modify uplinks. LAN access SHALL require explicit host authorization independently of caller input.

#### Scenario: Missing default bridge
- **WHEN** a caller requests DHCP without a default bridge configured
- **THEN** start fails before creating a TAP device and does not fall back to another network

#### Scenario: Unauthorized bridge
- **WHEN** the named bridge is not allowed or the backend cannot attach it
- **THEN** the host reports the reason without changing the host network

## ADDED Requirements

### Requirement: NAT isolates the host loopback
NAT SHALL be allowed unless the host forbids it and SHALL need the host's `passt`; a request the host cannot serve SHALL fail with `failed_precondition` saying which. A NAT machine SHALL be served by a passt process of its own that the host starts with the mapping of the gateway to the host's loopback switched off, and that ends with the machine on every path. The guest SHALL reach the outside, but SHALL NOT reach a service that listens only on the host's loopback.

#### Scenario: NAT forbidden or without passt
- **WHEN** a caller requests NAT on a host configured with `"nat": false`, or on one without passt
- **THEN** start fails with `failed_precondition` naming the cause and the host does not report `nat_network`

#### Scenario: NAT guest cannot reach host loopback
- **WHEN** a NAT guest connects to a TCP listener bound only to the host's 127.0.0.1, through the gateway or the host's own address
- **THEN** the connection fails and the listener sees no connection, while a listener on the host's outside address answers

#### Scenario: passt ends with the machine
- **WHEN** the machine is destroyed, its start fails, or the host is killed
- **THEN** no passt of the machine remains, and the next host kills one a dead host left
