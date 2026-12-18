## REMOVED Requirements

### Requirement: Private versioned host service
**Reason**: The workspace service `nestlet.host.v1.WorkspacesService` is removed; machines replace it (approved by the owner on 2026-12-18).
**Migration**: Create a machine (`CreateMachine`, optionally with `configured_image_id`, `nat` and `guest_tcp_port`) and own it through `OwnMachine`; roll back by reinstalling the previous host binary and `nestlet@0.2.0`.

### Requirement: Idempotent start after an uncertain reply
**Reason**: The workspace service `nestlet.host.v1.WorkspacesService` is removed; machines replace it (approved by the owner on 2026-12-18).
**Migration**: `CreateMachine` carries a `request_id`; a replay within retention returns the original machine (see Recoverable machine operations).

### Requirement: Truthful observation of workspace state
**Reason**: The workspace service `nestlet.host.v1.WorkspacesService` is removed; machines replace it (approved by the owner on 2026-12-18).
**Migration**: `GetMachine` reports the machine state and the forwarded endpoint; the process outcome is reported by the machine process stream.

### Requirement: Finite renewable ownership lease
**Reason**: The workspace service `nestlet.host.v1.WorkspacesService` is removed; machines replace it (approved by the owner on 2026-12-18).
**Migration**: A machine lives while its `OwnMachine` stream is open (see stream-bound-leases); `RenewMachineLease` renews a lease by id.

### Requirement: Release confirms only completed cleanup
**Reason**: The workspace service `nestlet.host.v1.WorkspacesService` is removed; machines replace it (approved by the owner on 2026-12-18).
**Migration**: `DeleteMachine` and owner-stream reclaim release resources only after confirmed termination (see stream-bound-leases).

### Requirement: Bound host admission and retention
**Reason**: The workspace service `nestlet.host.v1.WorkspacesService` is removed; machines replace it (approved by the owner on 2026-12-18).
**Migration**: The host bounds machines with `system.max_machines` and retained finished machines; `max_records` and `max_active` no longer exist.

### Requirement: Local host inventory
**Reason**: The workspace service `nestlet.host.v1.WorkspacesService` is removed; machines replace it (approved by the owner on 2026-12-18).
**Migration**: `ListMachines` (`nestlet ps`, `nestlet list`).

### Requirement: Workspace command attachment
**Reason**: The workspace service `nestlet.host.v1.WorkspacesService` is removed; machines replace it (approved by the owner on 2026-12-18).
**Migration**: Machine process streams with stdin, PTY and resize (`StartMachineProcess`); `nestlet run` uses them.

### Requirement: Explicit network mode for foreground attachment
**Reason**: The workspace service `nestlet.host.v1.WorkspacesService` is removed; machines replace it (approved by the owner on 2026-12-18).
**Migration**: Machines request `nat` network at creation; the CLI `--network` option needs `system.nat`.

### Requirement: Host-controlled system statistics for foreground sessions
**Reason**: The requirement is stated for foreground attachments of the removed workspace service; the host setting remains and now applies to image machines.
**Migration**: See the added requirement Host-controlled system statistics for image machines.

## MODIFIED Requirements

### Requirement: Negotiated local resource service
The host SHALL expose machine and durable resource operations in a separate versioned service on the private socket. It SHALL negotiate backend and guest features before use, authorize opaque handles in the owning scope, enforce admission and byte limits, and accept data streams rather than caller host paths.

#### Scenario: Older host
- **WHEN** the SDK requests machine creation from a host that does not serve the machines service
- **THEN** it reports an unsupported service without attempting any other start

#### Scenario: Foreign resource
- **WHEN** a plan references another owner's volume or snapshot
- **THEN** the host rejects it before starting a VM and discloses no resource contents

## ADDED Requirements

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
