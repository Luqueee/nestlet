# machine-volumes Specification

## Purpose

Define durable named data volumes that live independently of any machine and are mounted exclusively into one running machine at a time. Volumes are scoped to the host that created them; a volume handle is meaningful only on that host.

## Requirements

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

### Requirement: Volumes excluded from image commits
The system SHALL NOT include volume contents in an image produced by committing a machine. A commit of a machine with mounted volumes SHALL capture only the machine filesystem, and the resulting image SHALL NOT reference the volume.

#### Scenario: Commit with a mounted volume
- **WHEN** a caller commits a machine that has a volume mounted at `/data`
- **THEN** the image contains no files from the volume and a machine started from it has an empty `/data` directory unless a volume is mounted again
