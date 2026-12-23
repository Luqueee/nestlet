## MODIFIED Requirements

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
