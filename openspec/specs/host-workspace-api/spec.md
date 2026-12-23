# host-workspace-api Specification

## Purpose

Let a local consumer start, observe and release service workspaces through a host API without owning the VM process or using the guest control protocol.

## Requirements

### Requirement: Negotiated local resource service
The host SHALL expose machine and durable resource operations in a separate versioned service on the private socket. It SHALL negotiate backend and guest features before use, authorize opaque handles in the owning scope, enforce admission and byte limits, and accept data streams rather than caller host paths.

#### Scenario: Older host
- **WHEN** the SDK requests machine creation from a host that does not serve the machines service
- **THEN** it reports an unsupported service without attempting any other start

#### Scenario: Foreign resource
- **WHEN** a plan references another owner's volume or snapshot
- **THEN** the host rejects it before starting a VM and discloses no resource contents

### Requirement: Scoped resource resolution
The host SHALL resolve references only within the authorized owner, host and expected resource kind. It SHALL pin the resolved generation for an operation and its replay, reject stale handles and missing or ambiguous references, and reserve explicit machine names atomically. It SHALL NOT retry a failed lookup as a different kind, path or registry pull.

#### Scenario: Reused name
- **WHEN** a machine has been destroyed and another machine takes its name
- **THEN** the old handle fails and replaying an earlier fork request cannot select the replacement

#### Scenario: Conflicting names
- **WHEN** two independent forks request the same child name concurrently
- **THEN** at most one obtains the name and a conflict does not modify the winner or the source

#### Scenario: Ambiguous source
- **WHEN** a source string identifies different machines by ID and by name, or matches only an image tag
- **THEN** fork rejects the reference without creating a child

### Requirement: Recoverable machine operations
Mutations SHALL use scoped request IDs with bounded replay retention and serialize conflicting changes per resource. Replays within retention SHALL return the recorded outcome for identical input and reject changed input. An uncertain reply SHALL NOT cause automatic recreation after retention. Lease expiry SHALL reclaim running and stopped machine resources, not independently published artifacts. Unconfirmed cleanup SHALL remain observable and prevent unsafe reuse.

#### Scenario: Lost creation reply
- **WHEN** start succeeds but its reply is lost and the same request is retried within retention
- **THEN** the host returns the original machine identity and ownership without a second allocation

#### Scenario: Abandoned stopped machine
- **WHEN** the owner stops renewing after stop
- **THEN** expiry releases the retained writable disk and reports any incomplete cleanup without removing published images, volumes or checkpoints

### Requirement: Host-controlled system statistics for image machines
A shared local host SHALL allow its operator to opt in (`foreground_guest_statistics`) to an isolated guest system-statistics view for the command of an image machine. This setting SHALL default off, SHALL NOT be settable by guest argv or environment, and SHALL NOT enable network access. If the setting is enabled and the guest cannot provide the requested view, the host SHALL refuse the run instead of silently falling back.

#### Scenario: Opted-in compatible guest
- **WHEN** a local operator enables the setting and an image machine runs on a compatible guest
- **THEN** its command receives the isolated guest system-statistics view

#### Scenario: Setting omitted
- **WHEN** the setting is omitted
- **THEN** the current restricted process-only procfs remains in effect

#### Scenario: Incompatible guest
- **WHEN** the operator enables the view and the guest cannot provide it
- **THEN** the command does not start and the host attempts cleanup

### Requirement: Short machine IDs
The host SHALL assign each new machine a random 12-character lowercase hexadecimal ID that no machine in its registry holds. Clients SHALL treat IDs as opaque strings. Machines kept from an earlier version SHALL keep their existing ID.

#### Scenario: Create a machine
- **WHEN** a caller creates a machine
- **THEN** its ID has 12 lowercase hexadecimal characters and every machine operation accepts it

#### Scenario: Repeated ID
- **WHEN** the generated ID already belongs to a registered machine
- **THEN** the creation fails and the registered machine is unchanged
