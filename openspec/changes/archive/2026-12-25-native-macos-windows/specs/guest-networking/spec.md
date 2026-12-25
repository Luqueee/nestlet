# Spec Delta

## ADDED Requirements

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

## MODIFIED Requirements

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
