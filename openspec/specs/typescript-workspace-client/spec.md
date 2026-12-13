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

### Requirement: Client behavior is verified against the real host without a VM
The repository SHALL run the TypeScript client against the built `nestlet-host` through a borrowed socket, using placeholder assets that never boot a guest. When `NESTLET_REQUIRE_REAL_HOST=1` and the host binary is missing, the suite SHALL fail instead of skipping.

#### Scenario: Unknown image
- **WHEN** the client acquires an image ID that is not in the host catalog
- **THEN** it fails with a host RPC error carrying the invalid-argument code and no workspace remains

#### Scenario: Start fails in the host
- **WHEN** the host cannot prepare the catalog image
- **THEN** the lease rejects `failed` naming the reported kind, `status.primaryFailure` is `preparation`, release is confirmed, and the host process is unaffected

#### Scenario: Host exits mid-lease
- **WHEN** the host process is killed while a lease is held
- **THEN** the lease rejects within a bounded time and closing the client fails after its release deadline with an error naming the workspace

#### Scenario: Binary missing in CI
- **WHEN** `NESTLET_REQUIRE_REAL_HOST=1` and `NESTLET_HOST_BIN` does not exist
- **THEN** the suite fails with a message naming the variable

### Requirement: A lease reports why the host ended its workspace
When the host ends a workspace, the client SHALL set the lease status from the host before rejecting `failed`, SHALL expose the reported failure as a named kind in `primaryFailure` and `cleanupFailure`, and SHALL NOT expose the host's diagnostic text.

#### Scenario: Renewal rejected after the host fails the workspace
- **WHEN** the host fails the workspace and then rejects a renewal
- **THEN** the lease status is the host's last status, not the stale one, and the error names the kind

#### Scenario: Host unreachable
- **WHEN** both the renewal and the inspection fail
- **THEN** the lease rejects with the generic renewal error

### Requirement: Backend-specific host requirements
A private host launch SHALL require what the selected backend needs: for `qemu`, Linux x64 and an accessible `/dev/kvm`; for `vz`, macOS arm64. Otherwise it SHALL fail before starting any process and name the missing requirement.

#### Scenario: Backend does not fit the host
- **WHEN** a private launch selects `vz` on a non-macOS or non-arm64 host, or `qemu` on a host without `/dev/kvm`
- **THEN** the client fails before starting any process and names the missing requirement

#### Scenario: Backend fits the host
- **WHEN** a private launch selects `vz` on macOS arm64 with an absolute helper path
- **THEN** the client writes the backend section to the owner-only host configuration and launches the host
