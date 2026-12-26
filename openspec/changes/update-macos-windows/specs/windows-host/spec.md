## MODIFIED Requirements

### Requirement: Unavailable features on Windows
A Windows host SHALL refuse shared directories, memory snapshots, system disks, `build` and bridges before creating anything, naming the feature and Windows, and SHALL NOT declare them as capabilities. The CLI SHALL refuse a system host the same way.

#### Scenario: Shared directory
- **WHEN** a user runs `nestlet volume create code --path C:\code` or `nestlet run --volume code:/code alpine`
- **THEN** the command fails saying that shared directories are not available on Windows, and no volume or machine is left

#### Scenario: Memory snapshot
- **WHEN** a user runs `nestlet snapshot box s1 --memory`
- **THEN** it fails saying that memory snapshots are not available on Windows, and the machine keeps running
