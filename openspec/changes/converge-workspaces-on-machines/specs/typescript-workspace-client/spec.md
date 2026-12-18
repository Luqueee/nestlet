## REMOVED Requirements

### Requirement: Managed local workspace client
**Reason**: The workspace lease API (`client.acquire`, `WorkspaceLease`) is removed from `nestlet` 0.3.0 (approved by the owner on 2026-12-18).
**Migration**: Use machines: `Machine.start(...)` or `client.machines`; roll back by reinstalling `nestlet@0.2.0` and the previous host binary. The added requirement Managed local machine client states the client that remains.

### Requirement: Preserve lease ownership on failure
**Reason**: The workspace lease API (`client.acquire`, `WorkspaceLease`) is removed from `nestlet` 0.3.0 (approved by the owner on 2026-12-18).
**Migration**: Use machines: `Machine.start(...)` or `client.machines`; roll back by reinstalling `nestlet@0.2.0` and the previous host binary.

### Requirement: Client behavior is verified against the real host without a VM
**Reason**: The workspace lease API (`client.acquire`, `WorkspaceLease`) is removed from `nestlet` 0.3.0 (approved by the owner on 2026-12-18).
**Migration**: Use machines: `Machine.start(...)` or `client.machines`; roll back by reinstalling `nestlet@0.2.0` and the previous host binary.

### Requirement: A lease reports why the host ended its workspace
**Reason**: The workspace lease API (`client.acquire`, `WorkspaceLease`) is removed from `nestlet` 0.3.0 (approved by the owner on 2026-12-18).
**Migration**: Use machines: `Machine.start(...)` or `client.machines`; roll back by reinstalling `nestlet@0.2.0` and the previous host binary.

## ADDED Requirements

### Requirement: Managed local machine client
The library SHALL provide `createNestletClient`, whose `machines` give typed machine operations over the compatible Unix-socket host API. It SHALL connect to a caller-supplied host or lazily launch a private owned host with owner-only configuration and socket permissions. Import and client creation SHALL perform no infrastructure acquisition.

#### Scenario: Use a private host
- **WHEN** a caller starts two machines through one private client
- **THEN** they have distinct IDs, share the host, and can be destroyed independently

#### Scenario: Use a borrowed host
- **WHEN** a client connected to an existing host closes
- **THEN** it destroys only the machines it owns and does not stop that host

#### Scenario: Unused client
- **WHEN** a client is created and closed without a machine call
- **THEN** no host is contacted or launched
