## MODIFIED Requirements

### Requirement: Unavailable features on macOS
A macOS host SHALL refuse shared directories, snapshots and forks of any kind, system disks, `build` and bridges before creating anything, naming the feature and macOS, and SHALL NOT declare them as capabilities. The CLI SHALL refuse a system host the same way.

#### Scenario: Shared directory
- **WHEN** a user runs `nestlet volume create code --path ./code` or `nestlet run --volume code:/code alpine`
- **THEN** the command fails saying that shared directories are not available on macOS, and no volume or machine is left

#### Scenario: SDK asks what is available
- **WHEN** a client reads the capabilities of a macOS host
- **THEN** snapshots, directory volumes, system disks and bridges are reported as unavailable and NAT as available

#### Scenario: Update
- **WHEN** a user runs `nestlet update`
- **THEN** the command is not refused and updates the installation as `cli-update` says
