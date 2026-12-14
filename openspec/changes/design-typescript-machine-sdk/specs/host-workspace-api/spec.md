# Spec Delta

## ADDED Requirements

### Requirement: Negotiated local resource service
The host SHALL expose machine and durable resource operations in a separate versioned service on the private socket. It SHALL negotiate backend and guest features before use, authorize opaque handles in the owning scope, enforce admission and byte limits, and accept data streams rather than caller host paths. Existing v1 acquisition, release and configured image selection SHALL remain unchanged.

#### Scenario: Older host
- **WHEN** the SDK requests machine creation from a v1-only host
- **THEN** it reports an unsupported service without attempting a v1 start or altering v1 clients' ability to acquire workspaces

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
