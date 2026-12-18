# machine-volumes Specification

## Purpose

Define durable named data volumes that live independently of any machine and are mounted exclusively into one running machine at a time. Volumes are scoped to the host that created them; a volume handle is meaningful only on that host.

## Requirements

### Requirement: Volume creation
The system SHALL provide `Volume.create(name, size)` which creates an empty, durable volume on the connected host and returns a host-scoped handle. The name SHALL be unique within that host and the size SHALL be a positive byte count within host policy limits. The system SHALL reject a duplicate name, an invalid name or an out-of-policy size without creating anything.

#### Scenario: Create a volume
- **WHEN** a caller invokes `Volume.create("data", size)` with an unused name and a permitted size
- **THEN** the host creates an empty volume and returns a handle that reports its name and size

#### Scenario: Duplicate name
- **WHEN** a caller creates a volume whose name already exists on the same host
- **THEN** the call fails with a distinguishable already-exists error and the existing volume is unchanged

#### Scenario: Size above host policy
- **WHEN** the requested size exceeds the host limit or available quota
- **THEN** the call fails with a distinguishable quota error and no storage remains allocated

### Requirement: Volume lookup and removal
The system SHALL provide `Volume.open(name)` to obtain a handle to an existing volume and `Volume.remove(name)` to delete one. Removal SHALL fail while the volume is mounted by any machine, and SHALL irreversibly release its storage when it succeeds. A handle SHALL NOT be usable against a different host than the one that issued it.

#### Scenario: Open existing volume
- **WHEN** a caller opens a volume that exists on the host
- **THEN** the call returns a handle reporting its name, size and whether it is currently mounted

#### Scenario: Open missing volume
- **WHEN** a caller opens a name that does not exist
- **THEN** the call fails with a distinguishable not-found error

#### Scenario: Remove a mounted volume
- **WHEN** a caller removes a volume that a running machine has mounted
- **THEN** the call fails with a distinguishable in-use error and the data remains intact

#### Scenario: Remove an unmounted volume
- **WHEN** a caller removes a volume that no machine has mounted
- **THEN** the volume and its storage are deleted and later opens report not-found

### Requirement: Mounting at an absolute path
The system SHALL provide `mount(volume, absolutePath)` on machine configuration to attach a volume at a guest path. The path SHALL be absolute and normalized, SHALL NOT contain traversal segments, and SHALL NOT overlap another mount of the same machine. The system SHALL reject a violating mount before the machine starts. The system SHALL report the effective mounts of a running machine.

#### Scenario: Mount a volume
- **WHEN** a machine is configured with `mount(volume, "/data")` and started
- **THEN** the guest sees the volume contents at `/data` and the machine reports that mount

#### Scenario: Relative path rejected
- **WHEN** a mount path is relative or contains `..`
- **THEN** configuration fails with a validation error and no machine is started

#### Scenario: Overlapping mounts
- **WHEN** two mounts of one machine target the same path or one nested inside the other
- **THEN** configuration fails with a validation error

### Requirement: Exclusive ownership until stop
The system SHALL allow a volume to be mounted by at most one machine at a time. Ownership SHALL begin when the machine starts with the mount and SHALL end only when that machine has stopped and the host has released the volume, including after a crash or host-side cleanup. A second machine requesting the volume while owned SHALL fail to start with a distinguishable in-use error and SHALL NOT receive partial access.

#### Scenario: Second machine denied
- **WHEN** machine A runs with volume `data` mounted and machine B is started requesting `data`
- **THEN** B fails to start with an in-use error naming no secret data and A is unaffected

#### Scenario: Reuse after stop
- **WHEN** machine A stops and the host confirms release
- **THEN** a new machine can mount `data` and sees the data that A wrote and flushed

#### Scenario: Owner crash
- **WHEN** the owning machine terminates abnormally
- **THEN** the host releases ownership during cleanup so the volume does not remain locked indefinitely

### Requirement: Volumes excluded from image commits
The system SHALL NOT include volume contents in an image produced by committing a machine. A commit of a machine with mounted volumes SHALL capture only the machine filesystem, and the resulting image SHALL NOT reference the volume.

#### Scenario: Commit with a mounted volume
- **WHEN** a caller commits a machine that has a volume mounted at `/data`
- **THEN** the image contains no files from the volume and a machine started from it has an empty `/data` directory unless a volume is mounted again

### Requirement: Volumes and checkpoints
Until the system can capture and restore volumes safely and coherently, it SHALL reject `snapshot` and `fork` of a machine that has any volume mounted, with a distinguishable unsupported-with-volumes error. It SHALL NOT silently omit the volume, share it between clones or copy it implicitly.

#### Scenario: Snapshot rejected
- **WHEN** a caller snapshots a machine with a mounted volume
- **THEN** the call fails with the unsupported error and the machine continues running unchanged

#### Scenario: Fork rejected
- **WHEN** a caller forks a machine with a mounted volume
- **THEN** the call fails with the unsupported error and no clone is created

### Requirement: Volume data isolation and cleanup
The system SHALL keep each volume's data inaccessible to machines that do not own it and to callers without host authorization to the volume. The system SHALL NOT delete a volume implicitly when a machine stops. The system SHALL remove temporary state belonging to a failed creation or mount attempt.

#### Scenario: Data persists across machine lifetime
- **WHEN** a machine writes data to a mounted volume, flushes and stops
- **THEN** the volume and its data remain until explicitly removed

#### Scenario: Failed creation cleaned up
- **WHEN** volume creation fails partway
- **THEN** no partial volume is visible and its storage is released
