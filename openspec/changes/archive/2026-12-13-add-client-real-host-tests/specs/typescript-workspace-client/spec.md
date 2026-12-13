## ADDED Requirements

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
