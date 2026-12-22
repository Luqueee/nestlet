# machine-checkpoints Specification

## Purpose

Define coordinated disk and memory checkpoints of a running machine, restoration into new machines and forking into independent clones. Checkpoints are host-scoped, backend-dependent and never degrade silently into a cold boot.

## Requirements

### Requirement: Snapshot capture
The system SHALL provide `vm.snapshot(name)` which captures the machine's disk state and memory state at a coordinated point and stores it as a named host-scoped snapshot. The system SHALL reject the call with a distinguishable unsupported error when the backend or the machine configuration cannot produce a consistent checkpoint. The system SHALL NOT report success for a partial capture.

#### Scenario: Snapshot a running machine
- **WHEN** a caller snapshots a running machine on a backend that reports checkpoint capability
- **THEN** a snapshot with the given name is stored and returned with its creation time and compatibility metadata

#### Scenario: Backend lacks capability
- **WHEN** the backend does not report checkpoint capability
- **THEN** the call fails with an unsupported error and the machine is unchanged

#### Scenario: Duplicate name
- **WHEN** a snapshot with that name already exists on the host
- **THEN** the call fails with an already-exists error and the existing snapshot is unchanged

#### Scenario: Capture failure
- **WHEN** capture fails partway
- **THEN** no partial snapshot is visible and temporary state is removed

### Requirement: Restore into a new machine
The system SHALL provide `Machine.restore(snapshot)` which starts a new machine from a snapshot's disk and memory state. Restore SHALL fail with a distinguishable error, and SHALL NOT fall back to a cold boot or a disk-only start, when the snapshot is missing, corrupt or incompatible. A restored machine SHALL be independent of the snapshot, so later changes to either do not affect the other.

#### Scenario: Restore succeeds
- **WHEN** a caller restores a compatible snapshot
- **THEN** a new machine starts with the captured memory and disk state and is usable through the normal machine API

#### Scenario: No silent cold boot
- **WHEN** restore cannot load the memory state
- **THEN** the call fails and no machine is started

#### Scenario: Restore twice
- **WHEN** a caller restores the same snapshot two times
- **THEN** two independent machines run, and writes in one are not visible in the other or in the snapshot

### Requirement: Fork into independent clones
`Machine.fork(source, options?)` SHALL cold boot a new machine from a consistent disk view of a running Machine selected by object, name or ID. It SHALL preserve the running source, never copy RAM or resume processes, and publish no image or named snapshot. Live disk capture SHALL be negotiated independently of memory checkpoints. Unsupported capture SHALL fail without silently booting the original base image.

#### Scenario: Disk changes without runtime state
- **WHEN** a caller writes a marker, starts a transient process and forks the machine on a disk-capable backend without memory restore
- **THEN** the child has the marker and a fresh boot ID but not the process, the source continues running and no named artifact is created

#### Scenario: Concurrent children
- **WHEN** three calls fork the same unchanged source by object, name and ID in parallel
- **THEN** each gets a separate lease, identity and writable overlay; writes and destruction of one do not affect the others, even after the source is destroyed

### Requirement: Child configuration
Fork options SHALL accept `name`, `cpus`, `memory` and `network`. Defaults SHALL preserve source CPU count, memory and offline or NAT mode, not the source name or live connections. Overrides SHALL use normal start validation without mutating the parent. A child SHALL receive fresh machine and network identities and, for servers, distinct SSH host keys before exposure or fail closed.

#### Scenario: Independent DHCP child
- **WHEN** an offline parent is forked with `{ name: 'web', cpus: 2, memory: '4GB', network: 'dhcp' }` on an authorized host
- **THEN** only the child receives the requested configuration, a new MAC and an observed DHCP lease

#### Scenario: Failed sibling
- **WHEN** a concurrent fork fails validation or cannot provision a distinct identity
- **THEN** that request leaks no child or attachment, does not expose a duplicate identity and leaves other successful forks usable

### Requirement: Snapshot lookup and removal
The system SHALL provide `Snapshot.open(name)` to obtain a handle to an existing snapshot and `Snapshot.remove(name)` to delete it. Removal SHALL NOT affect machines already restored from the snapshot. Removal of a missing snapshot SHALL fail with a not-found error.

#### Scenario: Open a snapshot
- **WHEN** a caller opens an existing snapshot
- **THEN** the handle reports its name, creation time, source image and compatibility metadata

#### Scenario: Remove with live clones
- **WHEN** a snapshot is removed while machines restored from it are running
- **THEN** the snapshot is deleted and those machines continue to run unaffected

### Requirement: Compatibility checks
The system SHALL record with each snapshot the backend, machine type, guest architecture, CPU feature set, memory size, device configuration and protocol version needed to restore it. Restore SHALL verify these against the target host and fail with a distinguishable incompatibility error naming the mismatching property when any differs. The system SHALL NOT claim restore support for a combination that has not been verified.

#### Scenario: Different host CPU
- **WHEN** a snapshot is restored on a host whose CPU features do not satisfy the recorded set
- **THEN** restore fails with an incompatibility error naming the CPU features

#### Scenario: Protocol mismatch
- **WHEN** the recorded guest protocol version is unsupported by the host
- **THEN** restore fails with an incompatibility error

### Requirement: Network restrictions
The system SHALL reject `snapshot` and `fork` of a machine with bridged networking until bridged checkpoints are verified safe, with a distinguishable unsupported-with-bridge error. For NAT, the system SHALL NOT preserve established connections: after restore or fork, existing connections SHALL be treated as closed, and guest software SHALL be expected to reconnect. Networkless machines SHALL be unaffected by this requirement.

#### Scenario: Bridged snapshot rejected
- **WHEN** a caller snapshots a machine with bridged networking
- **THEN** the call fails with the unsupported error and no snapshot is stored

#### Scenario: NAT connections dropped
- **WHEN** a machine with an open NAT connection is restored or forked
- **THEN** the connection is not preserved and the guest observes it as closed or reset

#### Scenario: Both clones share address risk
- **WHEN** a NAT machine is forked
- **THEN** each clone receives its own host-side NAT state and does not take over the original's connections

### Requirement: Volumes and checkpoints
Snapshots and forks with directory mounts SHALL require the caller to choose live sharing or independent copying as specified by `shared-directory-volumes`. Restore SHALL retain that choice and each mount's access mode. Source directory contents SHALL NOT be rolled back by restore.

#### Scenario: Volume present
- **WHEN** a caller snapshots a machine with a directory volume and chooses shared mode
- **THEN** the snapshot keeps a reference to the same live directory and restoring it does not revert directory contents

#### Scenario: Copy mode and multiple restores
- **WHEN** a caller snapshots a mounted directory in copy mode and restores that snapshot twice
- **THEN** each restore gets an independent copy of the snapshot's copied data and neither changes the source or the other restore

#### Scenario: Fork in copy mode
- **WHEN** a caller forks a machine in copy mode
- **THEN** each child receives independent copied directory data and the source directory remains unchanged

### Requirement: Secret and identity exposure
The host SHALL restrict snapshots to authorized local callers and warn that guest memory can contain credentials. Before use, clones SHALL report refresh status for machine identifiers, hostname, entropy, clock and network identity. Only guest-confirmed changes SHALL be reported as refreshed.

#### Scenario: Secrets warning
- **WHEN** a caller creates a snapshot
- **THEN** the returned metadata flags that memory contents are included and the snapshot is accessible only to authorized callers

#### Scenario: Clone identity
- **WHEN** a caller forks a machine
- **THEN** the result reports which identity attributes were refreshed and which remain shared with the original

#### Scenario: Clock after restore
- **WHEN** a machine is restored or forked
- **THEN** the host reports the clock adjustment outcome, and does not claim success when the guest has not confirmed it

### Requirement: Cleanup
The system SHALL remove temporary files, partial snapshots and half-started clones when capture, restore or fork fails or when the caller disconnects mid-operation. A snapshot SHALL persist until explicitly removed and SHALL NOT be deleted implicitly when its source machine stops.

#### Scenario: Source stops
- **WHEN** the source machine of a snapshot stops
- **THEN** the snapshot remains restorable

#### Scenario: Caller disconnects during fork
- **WHEN** the caller disconnects before fork completes
- **THEN** the host removes the incomplete clone and unreferenced temporary disk state, retaining backing still used by the source or siblings
