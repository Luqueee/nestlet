# typescript-workspace-client Specification

## Purpose

Let TypeScript consumers create and manage local Nestlet workspace leases without invoking a CLI or implementing the host protocol.

## Requirements

### Requirement: Managed local workspace client

The library SHALL provide typed workspace acquisition, status, failure observation and release over the compatible Unix-socket host API. It SHALL connect to a caller-supplied host or lazily launch a private owned host with owner-only configuration and socket permissions. Import SHALL perform no infrastructure acquisition.

#### Scenario: Acquire from a private host
- **WHEN** a caller acquires two workspaces through one private client
- **THEN** they have distinct IDs, share the host, and can be released independently

#### Scenario: Use a borrowed host
- **WHEN** a client connected to an existing host closes
- **THEN** it releases only its owned workspaces and does not stop that host

### Requirement: Preserve lease ownership on failure

The client SHALL renew while workspaces prepare and run. It SHALL release an uncertain acquisition by the original ID under an independent deadline, require confirmed release, and retain diagnostics for unresolved cleanup. It SHALL distinguish confirmed terminal states from lost observation.

#### Scenario: Start acknowledgment is lost
- **WHEN** Start is cancelled before the client knows whether the host accepted it
- **THEN** the client releases the original ID without starting a second workspace

#### Scenario: Release cannot be confirmed
- **WHEN** acquisition fails and release cannot be confirmed
- **THEN** both failures remain visible and an owned live host is not forcibly stopped underneath the uncertain workspace
