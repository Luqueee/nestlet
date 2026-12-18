## REMOVED Requirements

### Requirement: Configured OCI image compatibility
**Reason**: The host `images` map and the `configured_image_id` creation field were leftovers of the removed workspace service. The machine catalog is now the only image source, filled by pull, load or build.
**Migration**: Replace a configured image ID with a catalog reference (`alpine`, a digest) or load the layout into the catalog with `loadImage`. The wire field `configured_image_id` is reserved.

## ADDED Requirements

### Requirement: One machine source
A machine creation request SHALL specify exactly one source: a catalog image reference or a system disk. A request with both, or with a removed configured-image field, SHALL be rejected before creating a machine.

#### Scenario: Conflicting machine sources
- **WHEN** a creation request specifies both a catalog image and a system disk
- **THEN** the host rejects the request before creating a machine

#### Scenario: Removed configured image field
- **WHEN** a request sets the reserved `configured_image_id` field
- **THEN** the host rejects it before creating a machine and names the catalog as the replacement

## MODIFIED Requirements

### Requirement: Direct local machine experience

The SDK SHALL offer a direct machine-oriented local entry point without requiring application code to supply a socket path, host configuration or asset paths, and without managing a workspace lease. It SHALL use the canonical machine protocol, connect to the shared local host when one answers on the standard socket and otherwise launch a private host with the same defaults, while keeping machine lifecycle and policy in the Rust host. An explicitly configured existing host MAY remain available.

#### Scenario: Start and dispose a local machine

- **WHEN** an application starts a machine using the language's direct local API with no arguments
- **THEN** it receives a machine handle without providing a socket or acquiring a workspace lease, and disposal releases its owned machine and associated resources

#### Scenario: Local runtime is unavailable

- **WHEN** the local runtime, installed assets or `/dev/kvm` are unavailable
- **THEN** the SDK reports an actionable failure naming `nestlet setup` and does not download artifacts, report a machine as started or connect to a host other than the standard socket or an explicit one

#### Scenario: Managed host ownership

- **WHEN** a managed local host or its owning application exits or fails during startup
- **THEN** cleanup and any uncertain outcome follow the reviewed ownership and recovery contract, without stopping an explicitly attached or shared host

#### Scenario: Concurrent local starts

- **WHEN** an application starts multiple machines concurrently through its local SDK
- **THEN** it shares one initialized host (shared or private) and no completed operation or machine is interrupted by another handle's disposal

#### Scenario: Applications use the same persistent store

- **WHEN** two applications start separate managed hosts using the same persistent store
- **THEN** both hosts can run concurrently without deleting or modifying the other's active staging or runtime files

#### Scenario: Conflicting persistent operations

- **WHEN** different hosts perform conflicting operations on the same image, disk or volume
- **THEN** the host serializes or rejects the conflict without corrupting data or removing resources in use

#### Scenario: Owning application disappears

- **WHEN** the application owning a managed host exits unexpectedly
- **THEN** the host detects loss of the owning application and attempts to reclaim its machines before exiting; cleanup is not represented as confirmed without evidence

#### Scenario: Managed host server dies

- **WHEN** the host server dies while its supervisor is alive
- **THEN** the supervisor terminates its managed process group without signaling unrelated processes and reports uncertain cleanup if termination cannot be confirmed

#### Scenario: Supervisor dies forcibly

- **WHEN** a managed supervisor dies forcibly while its process group may still contain guests
- **THEN** a later host does not sweep that session while its processes may remain alive and does not signal a process solely by a recorded PID or process-group number
