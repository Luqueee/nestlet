## MODIFIED Requirements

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
