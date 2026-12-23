# shared-directory-volumes Specification

## Purpose

Define volumes that share a host directory with machines: registration, access under the caller's identity, ownership, copies and lifecycle.

## Requirements

### Requirement: Register a host directory
The host SHALL create a named directory volume for the caller. With a path, it SHALL register an existing absolute host directory, validating access as the caller without altering its contents. Without a path, it SHALL create a new owner-accessible directory in host-managed storage. Create and lookup SHALL report its host path. Machines SHALL mount registered names, not arbitrary host paths.

#### Scenario: Register a directory
- **WHEN** a caller creates `data` with an accessible absolute directory
- **THEN** the host registers it under that caller and returns its handle

#### Scenario: Create without a path
- **WHEN** a caller creates `data` without a host path
- **THEN** the host creates an empty owner-accessible directory in managed storage and returns its host path

#### Scenario: Recreate a removed name
- **WHEN** a caller unregisters a managed directory volume and creates a volume with the same name again
- **THEN** the host creates a distinct empty directory and does not reuse or alter the preserved old data

#### Scenario: Another user's directory
- **WHEN** the caller lacks access to a directory
- **THEN** registration fails without exposing its contents

#### Scenario: Duplicate name
- **WHEN** the caller registers an existing name
- **THEN** the host returns already-exists and leaves the existing registration unchanged

### Requirement: Directory access remains bounded by the owner
The host SHALL serve directory operations with no more host filesystem authority than the owning caller. It SHALL preserve this boundary after pathname changes, symbolic links, restarts and permission changes, or fail closed. An unsupported safe serving mode SHALL be rejected.

#### Scenario: Directory replaced after registration
- **WHEN** a registered path is replaced with a directory inaccessible to its owner
- **THEN** starting a mount fails rather than exposing the replacement

#### Scenario: Symlink escapes the directory
- **WHEN** guest access resolves a link outside the registered directory
- **THEN** it cannot access the outside target through the share

#### Scenario: Root-owned directory
- **WHEN** a root caller mounts a directory accessible only to root
- **THEN** the host can use a root-identity daemon confined to that directory, with reduced capabilities and seccomp

### Requirement: Shared and read-only mounts
A directory volume SHALL support concurrent mounts from multiple machines. Each mount SHALL explicitly select read-only or read-write access, and read-only SHALL be enforced for every guest filesystem operation. The host SHALL report the selected mode.

#### Scenario: Multiple writers
- **WHEN** two machines mount the same directory read-write
- **THEN** writes reach the same host directory, subject to the documented automatic-cache consistency limits

#### Scenario: Read-only mount
- **WHEN** a guest attempts to change a read-only mount
- **THEN** the operation fails and the host directory is unchanged

### Requirement: Guest-visible ownership
Each mount SHALL allow a caller to select the guest-visible UID and GID for files owned by the directory's host owner, defaulting to `0:0`. Guest operations SHALL remain bounded by the host owner's permissions. The host SHALL report the selected IDs and preserve them across snapshot and fork. Documentation SHALL state that multiple guest owners do not map to distinct host identities.

#### Scenario: Non-root guest owner
- **WHEN** a caller mounts a directory with guest-visible UID and GID `1001:1001` and that guest user creates a private file
- **THEN** the file is shown as owned by `1001:1001` and that guest user can read it

#### Scenario: Default guest owner
- **WHEN** a mount omits guest-visible ownership
- **THEN** files owned by the host owner are shown as owned by `0:0` in the guest

### Requirement: Remove a registration
A volume lookup SHALL be scoped to its owner. Removing a volume SHALL fail while a machine or checkpoint still depends on its registration. Otherwise removal SHALL unregister it without deleting or modifying the host directory or its contents.

#### Scenario: Remove an unused volume
- **WHEN** its owner removes an unused registration, whether its directory was supplied or created by the host
- **THEN** the registration disappears and its directory and contents remain at the previously reported path

#### Scenario: Remove a mounted volume
- **WHEN** its owner removes a registration used by a machine
- **THEN** the host reports in-use and preserves the registration and data

### Requirement: Directory volume checkpoint modes
A memory snapshot or fork with directory mounts SHALL require an explicit choice between sharing the live directory and creating an independent copy. The choice and resulting mount modes SHALL persist through restoration. No silent fallback between modes is permitted. A disk snapshot excludes directory mounts and SHALL reject a mode.

#### Scenario: Share a directory
- **WHEN** a caller selects shared mode for a memory snapshot or fork
- **THEN** the source and derived machines use the same live directory and restoring does not roll its files back

#### Scenario: Copy a directory
- **WHEN** a caller selects copy mode
- **THEN** the host creates independent directory data for the memory snapshot or fork and later writes do not alter the source

#### Scenario: Choice omitted
- **WHEN** a caller requests a memory snapshot or fork with directory mounts but no mode
- **THEN** the host rejects the operation without publishing a partial checkpoint or clone

#### Scenario: Mode on a disk snapshot
- **WHEN** a caller supplies a mode for a disk snapshot
- **THEN** the host rejects the request and stores nothing

### Requirement: Copy consistency and cleanup
A directory copy SHALL NOT be described as atomic or synchronized with guest memory. Callers SHALL be told to stop all external writers when a coherent copy matters. A failed copy SHALL leave the source unchanged and SHALL NOT publish a partial checkpoint or clone. Deleting a checkpoint SHALL NOT delete caller-owned source directories.

#### Scenario: Writer modifies files during copy
- **WHEN** an external writer changes the source while a copy runs
- **THEN** the copy may contain a mix of versions and this limitation is documented

#### Scenario: Copy fails
- **WHEN** copying a directory fails
- **THEN** the host reports the failure and removes incomplete host-managed copies without changing the source

### Requirement: Legacy image volume data is preserved
The host SHALL NOT silently delete or overwrite existing image-backed volume data when adopting directory volumes. An old registry containing image volumes SHALL fail with an actionable diagnostic until the operator explicitly resolves it.

#### Scenario: Existing image volume
- **WHEN** a host opens a registry containing an image volume
- **THEN** it refuses the incompatible registry and preserves the image and registry unchanged

### Requirement: Linux QEMU transport
On supported Linux QEMU hosts, directory mounts SHALL use virtiofsd and a guest capable of virtio-fs. The SDK engine SHALL include the required virtiofsd executable. If the backend or secure serving mode is unavailable, the host SHALL reject the mount with an actionable error.

#### Scenario: Unsupported backend
- **WHEN** a caller requests a directory mount on an unsupported backend
- **THEN** the host rejects it rather than silently dropping the mount

#### Scenario: Missing virtiofsd
- **WHEN** a host cannot locate a usable virtiofsd
- **THEN** it reports the missing prerequisite and does not start the machine
