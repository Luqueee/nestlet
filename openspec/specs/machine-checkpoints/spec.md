# machine-checkpoints Specification

## Purpose

Define coordinated disk and memory checkpoints of a running machine, restoration into new machines and forking into independent clones. Checkpoints are host-scoped, backend-dependent and never degrade silently into a cold boot.

## Requirements

### Requirement: Snapshot capture
`vm.snapshot(name)` SHALL capture a running machine's disk from one consistent view, after asking the guest to sync, as a named disk snapshot. An explicit memory option SHALL capture disk and memory at a coordinated point instead. Capture SHALL leave the machine running, SHALL fail with a distinguishable unsupported error when the backend or machine cannot do it, and SHALL NOT report success for a partial capture or save another kind.

#### Scenario: Snapshot a running machine
- **WHEN** a caller snapshots a running machine started from an image or a system disk, without options
- **THEN** a disk snapshot with the given name is stored and returned with its creation time, kind and size, and the machine keeps running

#### Scenario: Snapshot memory
- **WHEN** a caller requests memory on a backend that reports checkpoint capability for that machine
- **THEN** a memory snapshot is stored and returned with its compatibility metadata

#### Scenario: Backend lacks capability
- **WHEN** the host does not report the capability for the requested kind, or memory is requested for an image machine
- **THEN** the call fails with an unsupported error and the machine is unchanged

#### Scenario: Duplicate name
- **WHEN** a snapshot of either kind with that name already exists for the caller
- **THEN** the call fails with an already-exists error and the existing snapshot is unchanged

#### Scenario: Capture failure
- **WHEN** capture fails partway
- **THEN** no partial snapshot is visible and temporary state is removed

### Requirement: Restore into a new machine
`Machine.restore(snapshot)` SHALL start a new machine from a memory snapshot's disk and memory state. Restore SHALL fail with a distinguishable error, and SHALL NOT fall back to a cold boot or a disk-only start, when the snapshot is missing, corrupt, incompatible or a disk snapshot. A restored machine SHALL be independent of the snapshot, so later changes to either do not affect the other.

#### Scenario: Restore succeeds
- **WHEN** a caller restores a compatible memory snapshot
- **THEN** a new machine starts with the captured memory and disk state and is usable through the normal machine API

#### Scenario: No silent cold boot
- **WHEN** restore cannot load the memory state, or the snapshot holds none
- **THEN** the call fails and no machine is started

#### Scenario: Restore twice
- **WHEN** a caller restores the same snapshot two times
- **THEN** two independent machines run, and writes in one are not visible in the other or in the snapshot

### Requirement: Fork into independent clones
`Machine.fork(source, options?)` SHALL cold boot a new machine from a consistent disk view of a running image or system Machine selected by object, name or ID. It SHALL preserve the running source, never copy RAM or resume processes, and publish no image or named snapshot. Live disk capture SHALL be negotiated independently of memory checkpoints. Unsupported capture SHALL fail without silently booting the original base image.

#### Scenario: Disk changes without runtime state
- **WHEN** a caller writes a marker, starts a transient process and forks the machine on a disk-capable backend without memory restore
- **THEN** the child has the marker and a fresh boot ID but not the process, the source continues running and no named artifact is created

#### Scenario: Concurrent children
- **WHEN** three calls fork the same unchanged source by object, name and ID in parallel
- **THEN** each gets a separate lease, identity and writable overlay; writes and destruction of one do not affect the others, even after the source is destroyed

#### Scenario: Fork an image machine
- **WHEN** a caller installs a package in a machine started from an image and forks it
- **THEN** the child has the package, including when the image contains no shell

### Requirement: Child configuration
Fork options SHALL accept `name`, `cpus`, `memory` and `network`. Defaults SHALL preserve source CPU count, memory and offline or NAT mode, not the source name or live connections. Overrides SHALL use normal start validation without mutating the parent. A child SHALL receive fresh machine and network identities and, for servers, distinct SSH host keys before exposure or fail closed.

#### Scenario: Independent DHCP child
- **WHEN** an offline parent is forked with `{ name: 'web', cpus: 2, memory: '4GB', network: 'dhcp' }` on an authorized host
- **THEN** only the child receives the requested configuration, a new MAC and an observed DHCP lease

#### Scenario: Failed sibling
- **WHEN** a concurrent fork fails validation or cannot provision a distinct identity
- **THEN** that request leaks no child or attachment, does not expose a duplicate identity and leaves other successful forks usable

### Requirement: Snapshot lookup and removal
The system SHALL provide `Snapshot.open(name)` to obtain a handle to an existing snapshot, a listing of the caller's snapshots, and `Snapshot.remove(name)` to delete one. Removal SHALL NOT affect machines already started or restored from the snapshot, or any other snapshot. Removal of a missing snapshot SHALL fail with a not-found error.

#### Scenario: Open a snapshot
- **WHEN** a caller opens an existing snapshot
- **THEN** the handle reports its name, kind, creation time, size and source image, and compatibility metadata for a memory snapshot

#### Scenario: Remove with live clones
- **WHEN** a snapshot is removed while machines started or restored from it are running
- **THEN** the snapshot is deleted and those machines continue to run unaffected

#### Scenario: List snapshots
- **WHEN** a caller lists snapshots
- **THEN** the result contains the caller's disk snapshots and the memory snapshots of the current host session or runtime, each with its kind and size

#### Scenario: Snapshot of a derived machine
- **WHEN** a machine started from snapshot A is saved as snapshot B and A is removed
- **THEN** B still starts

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
Memory snapshots and forks with directory mounts SHALL require the caller to choose live sharing or independent copying as specified by `shared-directory-volumes`. Restore SHALL retain that choice and each mount's access mode. A disk snapshot SHALL exclude directory mounts and their contents. Source directory contents SHALL NOT be rolled back by restore.

#### Scenario: Volume present
- **WHEN** a caller takes a memory snapshot of a machine with a directory volume and chooses shared mode
- **THEN** the snapshot keeps a reference to the same live directory and restoring it does not revert directory contents

#### Scenario: Copy mode and multiple restores
- **WHEN** a caller takes a memory snapshot of a mounted directory in copy mode and restores that snapshot twice
- **THEN** each restore gets an independent copy of the snapshot's copied data and neither changes the source or the other restore

#### Scenario: Fork in copy mode
- **WHEN** a caller forks a machine in copy mode
- **THEN** each child receives independent copied directory data and the source directory remains unchanged

#### Scenario: Disk snapshot with mounts
- **WHEN** a caller takes a disk snapshot of a machine with a directory mounted at `/data`
- **THEN** the snapshot holds no file from that directory and a machine started from it has no mount unless the caller requests one

### Requirement: Secret and identity exposure
The host SHALL restrict snapshots to authorized local callers and warn that a snapshot's disk, and its memory when included, can contain credentials. Before use, clones SHALL report refresh status for machine identifiers, hostname, entropy, clock and network identity. Only guest-confirmed changes SHALL be reported as refreshed.

#### Scenario: Secrets warning
- **WHEN** a caller creates a snapshot
- **THEN** the returned metadata states whether memory contents are included and the snapshot is accessible only to authorized callers

#### Scenario: Clone identity
- **WHEN** a caller forks a machine
- **THEN** the result reports which identity attributes were refreshed and which remain shared with the original

#### Scenario: Clock after restore
- **WHEN** a machine is restored or forked
- **THEN** the host reports the clock adjustment outcome, and does not claim success when the guest has not confirmed it

### Requirement: Cleanup
The system SHALL remove temporary files, partial snapshots and half-started clones when capture, restore or fork fails or when the caller disconnects mid-operation. A disk snapshot SHALL persist until explicitly removed, across host and runtime restarts. A memory snapshot SHALL last until removed or until its host session or runtime ends. Neither SHALL be deleted when its source machine stops.

#### Scenario: Source stops
- **WHEN** the source machine of a snapshot stops
- **THEN** the snapshot remains usable

#### Scenario: Caller disconnects during fork
- **WHEN** the caller disconnects before fork completes
- **THEN** the host removes the incomplete clone and unreferenced temporary disk state, retaining backing still used by the source or siblings

#### Scenario: Runtime ends
- **WHEN** the host restarts or the application that took a disk snapshot exits
- **THEN** a later host or application using the same store can list, start and remove it

### Requirement: Start from a disk snapshot
A caller SHALL be able to create a machine from a disk snapshot as an alternative to an image or a system disk. The machine SHALL boot normally with a private writable disk, and accept its own resources, network, mounts and name. It SHALL receive fresh identities as a fork does. A missing, damaged or memory snapshot SHALL fail without starting the original image.

#### Scenario: Start in a later run
- **WHEN** one application installs a package, takes a disk snapshot and exits, and another application starts a machine from it
- **THEN** the package is present and no earlier process is running

#### Scenario: Several machines from one snapshot
- **WHEN** a caller starts two machines from the same disk snapshot
- **THEN** writes in one are not visible in the other or in the snapshot

#### Scenario: Engine or image changed
- **WHEN** the SDK engine is upgraded or the source image's tag moves after the snapshot was taken
- **THEN** the machine still starts from the disk the snapshot captured

#### Scenario: Older host
- **WHEN** a client requests a disk snapshot, or a machine from one, on a host without that capability
- **THEN** the client fails before the request and saves no memory
