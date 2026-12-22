# Spec Delta

## MODIFIED Requirements

### Requirement: Direct local machine experience

The SDK SHALL offer a direct machine-oriented local entry point without requiring application code to supply a socket path, host configuration or asset paths, and without managing a workspace lease. It SHALL use the canonical machine protocol, connect to the shared local host when one answers on the standard socket and otherwise launch a private host with the same defaults, while keeping machine lifecycle and policy in the Rust host. An explicitly configured existing host MAY remain available.

#### Scenario: Start and dispose a local machine

- **WHEN** an application starts a machine using the language's direct local API with no arguments
- **THEN** it receives a machine handle without providing a socket or acquiring a workspace lease, and disposal releases its owned machine and associated resources

#### Scenario: Local runtime is unavailable

- **WHEN** the local runtime, installed assets or `/dev/kvm` are unavailable
- **THEN** the SDK reports an actionable failure naming `nestlet daemon install` and does not download artifacts, report a machine as started or connect to a host other than the standard socket or an explicit one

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

