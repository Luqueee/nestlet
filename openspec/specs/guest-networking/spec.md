# guest-networking Specification

## Purpose

Define optional connectivity for guest workloads and explicit host access to guest services without implying network-policy enforcement or unverified platform support.

## Requirements

### Requirement: Explicitly enabled guest network
The workspace SHALL remain disconnected by default. When the caller explicitly enables networking on a supported configuration, a guest configured with the required networking and resolver facilities SHALL be able to resolve names and make outbound TCP connections. Detected network setup failures SHALL be reported without claiming that applications are ready. The documentation SHALL identify required guest networking and resolver configuration.

#### Scenario: Default workspace
- **WHEN** a workspace starts without enabling networking
- **THEN** the runtime does not attach a guest network device

#### Scenario: Guest client connects
- **WHEN** networking is enabled and a configured guest resolves and connects to an available endpoint
- **THEN** it receives the endpoint's response without requiring a host application proxy

#### Scenario: Guest readiness is not network readiness
- **WHEN** guest control is ready but its network or application is not ready
- **THEN** the runtime does not report that network or application readiness has been established

### Requirement: Explicit host service forwarding
The caller SHALL be able to configure a TCP forwarding rule from an explicit IPv4 host loopback address and port to a guest address and port before starting the workspace. The runtime SHALL report the host endpoint only after its listener is successfully established; forwarding SHALL NOT imply guest application readiness. Rules SHALL NOT listen on non-loopback interfaces in this capability.

#### Scenario: Access a guest API
- **WHEN** a forwarded guest TCP service is listening and the caller connects to the configured host endpoint
- **THEN** the service receives the connection and the caller receives its response

#### Scenario: Port already in use
- **WHEN** another process owns the requested host address and port
- **THEN** workspace startup fails with an actionable binding error and attempts cleanup without affecting that process

#### Scenario: Application is not listening
- **WHEN** the host forwarding listener exists but the guest service has not started
- **THEN** the connection fails or remains subject to its connection deadline and is not reported as service readiness

### Requirement: Cooperative HTTP proxy configuration
The caller SHALL be able to provide HTTP and HTTPS proxy settings to an opted-in guest process before it starts. Explicit process environment values SHALL take precedence, without overriding unrelated values. Proxy settings SHALL NOT be represented as mandatory routing, a DNS policy, or a restriction on clients that ignore them. Diagnostics SHALL NOT include sensitive proxy settings.

#### Scenario: Cooperating HTTP client
- **WHEN** a process opts in to configured proxy settings and its HTTP client honors them
- **THEN** its HTTP and HTTPS requests can use the configured proxy

#### Scenario: Explicit process override
- **WHEN** an opted-in process explicitly supplies a proxy variable that conflicts with a workspace proxy value
- **THEN** the process's explicit value takes precedence

#### Scenario: Non-cooperating client
- **WHEN** a process ignores proxy settings
- **THEN** the runtime does not claim that its traffic passed through the proxy

### Requirement: Instance-scoped networking lifecycle
Forwarding and other host resources owned for a workspace SHALL remain associated with that instance, SHALL NOT affect another workspace, and SHALL be released on confirmed stop or partial startup cleanup. Failed or unconfirmed cleanup SHALL be reported rather than represented as successful.

#### Scenario: Two concurrent workspaces
- **WHEN** two workspaces use distinct host forwarding endpoints and one is stopped
- **THEN** its endpoint is released and the other workspace remains independently reachable

#### Scenario: Startup fails after resources are acquired
- **WHEN** a later startup stage fails after network resources are acquired
- **THEN** the runtime attempts to release only those resources it owns and reports any additional cleanup failure

### Requirement: Network verification scope
The implementation SHALL provide deterministic tests and an opt-in real-guest test using controlled endpoints, bounded timeouts and certificate validation. Documentation SHALL state tested hosts, guests, dependencies and limitations, and SHALL NOT claim proxy enforcement, Docker integration or untested platform support.

#### Scenario: Controlled real guest
- **WHEN** the opt-in test runs with all prerequisites
- **THEN** it verifies guest DNS and HTTP(S), confirms proxy traffic through a controlled proxy, and accesses a guest API through the host listener using bounded timeouts and HTTPS certificate validation

#### Scenario: Missing guest or host prerequisite
- **WHEN** a required fixture, executable, network facility or accelerator is unavailable
- **THEN** the test reports the missing prerequisite rather than claiming success

#### Scenario: Unverified host or policy
- **WHEN** only a particular host or cooperative proxy behavior has been tested
- **THEN** documentation does not present other hosts or mandatory proxy routing as verified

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

### Requirement: NAT isolates the host loopback
NAT SHALL be allowed unless the host forbids it and SHALL need the host's network program: `passt` on Linux, `nestlet-net` on macOS and Windows. A request the host cannot serve SHALL fail with `failed_precondition` saying which. A NAT machine SHALL be served by its own process of that program, started without any mapping to the host's loopback, that ends with the machine on every path. The guest SHALL reach the outside, but SHALL NOT reach a service that listens only on the host's loopback.

#### Scenario: NAT forbidden or without passt
- **WHEN** a caller requests NAT on a host configured with `"nat": false`, or on one without its network program
- **THEN** start fails with `failed_precondition` naming the cause and the host does not report `nat_network`

#### Scenario: NAT guest cannot reach host loopback
- **WHEN** a NAT guest connects to a TCP listener bound only to the host's 127.0.0.1, through the gateway or the host's own address
- **THEN** the connection fails and the listener sees no connection, while a listener on the host's outside address answers

#### Scenario: passt ends with the machine
- **WHEN** the machine is destroyed, its start fails, or the host is killed
- **THEN** no passt or `nestlet-net` of the machine remains, and on Linux the next host kills one a dead host left

### Requirement: A NAT guest cannot use the network program against the host
The network program of a NAT machine SHALL give its guest no way to open, list or close ports of the host, and SHALL drop traffic that the guest addresses to a loopback or unspecified address. `nestlet-net` SHALL end rather than keep more than 1 GiB of memory for its guest.

#### Scenario: Forged destination
- **WHEN** root in a NAT guest sends packets out of its network device to `127.0.0.1` or `0.0.0.0`, at a port where the host listens on its loopback
- **THEN** the listener sees no connection

#### Scenario: Guest asks the gateway for a port
- **WHEN** a NAT guest connects to every TCP port of its gateway and sends HTTP requests to those that accept
- **THEN** none of them opens, lists or closes a port, and the ports open on the host are only those its user published

#### Scenario: Guest floods the network
- **WHEN** root in a guest served by `nestlet-net` opens connections without end
- **THEN** that `nestlet-net` ends, the machine keeps running without network until it starts again, and other machines keep theirs
