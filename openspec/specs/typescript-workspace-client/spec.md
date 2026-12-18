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

### Requirement: Typed machine construction
`nestlet` SHALL export Machine, Image, SystemDisk, Network, Volume and Snapshot. Imports and builders SHALL perform no I/O. `Machine.start(image)` and `Machine.builder(name).image(image).start()` SHALL share defaults and validation for local tags and Image handles. Builders SHALL support cpus, memory, disk, network and mount. Start SHALL wait for guest control and configuration, not application readiness, without implicit pulls or image command execution.

#### Scenario: Equivalent minimal starts
- **WHEN** a caller uses either form for the same local image with no overrides
- **THEN** each gets a distinct controlled machine with the same resource defaults, no external NIC and the same pinned image digest

#### Scenario: Invalid plan
- **WHEN** a plan lacks both an image and a system disk, requests zero CPUs or supplies an invalid byte size
- **THEN** start fails before allocating a machine and identifies the offending field

### Requirement: Resource references and optional machine names
`Machine.start` and `.image` SHALL accept an Image or local tag/digest, `.system` a SystemDisk or generation ID, `.mount` a Volume or name/ID, `Machine.restore` a Snapshot or name/ID and `Machine.fork` a Machine or name/ID. Machine names SHALL be optional for builders, starts, forks and restores. Every new machine SHALL receive a unique ID regardless of name.

#### Scenario: Equivalent forms
- **WHEN** a caller uses a handle and then its corresponding identifier in each resource position
- **THEN** both select the same resource generation if unchanged, with the same authorization and validation

#### Scenario: Anonymous machines
- **WHEN** a caller starts two machines with `Machine.builder().image(image).start()` and forks one without options
- **THEN** all three are independently addressable by ID without supplying a name

#### Scenario: Wrong kind
- **WHEN** a caller supplies an Image object to fork or a Machine to restore
- **THEN** TypeScript rejects the call and untyped callers receive an invalid-reference error before allocation

### Requirement: Distinct system disk source
The builder SHALL accept exactly one of `image` and `system`. System machines SHALL support `seal` rather than `commit`. Successful seal SHALL leave the source stopped with a new private overlay required for any subsequent start. The SDK SHALL reject using an OCI handle as a boot disk or a disk generation as a memory checkpoint.

#### Scenario: Cold start from a sealed disk
- **WHEN** a caller uses `Machine.builder(name).system(await SystemDisk.open(id)).start()`
- **THEN** it starts a new server without restoring RAM or requiring an OCI tag

### Requirement: Commands and workspace files
A running machine SHALL expose `exec(argv)` for literal arguments and `exec(string)` for explicit guest shell execution, returning status, stdout and stderr separately. It SHALL distinguish nonzero exit from transport loss and bound time and output with observable limits. `files.read`, `files.write` and `files.upload` SHALL operate within the guest workspace, preserve binary contents and reject path escapes including symlink traversal. Only upload reads a caller-selected local source.

#### Scenario: Literal argument and exit status
- **WHEN** an argv command receives a shell metacharacter and exits 7 after writing both streams
- **THEN** the argument is not evaluated and the caller receives both streams and status 7

#### Scenario: File round trip
- **WHEN** the caller uploads or writes binary data and reads the destination
- **THEN** the bytes match and an attempted write through an escaping link fails without modifying its target

### Requirement: Owned machine lifecycle
A Machine SHALL expose its ID, state, `stop`, `start`, `restart`, `destroy` and async disposal. Stop SHALL retain the writable disk under the lease, restart SHALL preserve disk changes but not RAM, and destroy or async disposal SHALL release ephemeral resources without deleting durable resources. The SDK SHALL renew ownership while stopped or running and surface lease loss and incomplete cleanup.

#### Scenario: Restart and dispose
- **WHEN** a caller writes a file, restarts the machine and exits an `await using` scope exceptionally
- **THEN** the file survives restart and disposal attempts confirmed destruction even on that exceptional exit

#### Scenario: Terminal handle
- **WHEN** a caller destroys an already destroyed machine and then requests execution
- **THEN** destruction is idempotent and execution reports a terminal handle rather than starting another machine
