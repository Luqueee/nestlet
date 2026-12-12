## MODIFIED Requirements

### Requirement: Minimal guest Linux environment
The agent SHALL enable guest loopback independently of external networking. Workspace processes SHALL have private mounts for a minimal `/dev` and read-only, nosuid, nodev, noexec procfs with hidepid=2. Procfs SHALL show only process entries by default. The agent SHALL reject unsafe mountpoints and setup failures before execution.

#### Scenario: Offline services
- **WHEN** a process starts without external networking
- **THEN** it can communicate on loopback and use `/dev/null`, `/dev/zero`, `/dev/random` and `/dev/urandom` without access to the guest disk devices via that directory

#### Scenario: Restricted process view
- **WHEN** a default workspace process reads `/proc/self`
- **THEN** its process information is available but global entries such as `/proc/stat` and `/proc/sys` are absent

#### Scenario: Mount lifecycle
- **WHEN** a workspace process exits and no descendants retain its mounts
- **THEN** the agent can unmount the workspace disk without exporting virtual filesystems

#### Scenario: Invalid mountpoint
- **WHEN** an image provides a symlink or non-directory at `/dev` or `/proc`
- **THEN** setup fails without following the entry or starting the workload

## ADDED Requirements

### Requirement: Isolated foreground guest statistics
An explicit trusted-host opt-in MAY add guest-wide statistics to the foreground procfs only within a separate PID namespace. It SHALL preserve the required mount protections, hide the guest control agent, and prevent remounting or writing to procfs.

#### Scenario: Guest monitoring tools
- **WHEN** the trusted local host opts in for a compatible foreground workspace and the image has `htop` or `top` installed
- **THEN** the tool starts and reads guest CPU and memory statistics, while processes outside the workspace PID namespace remain invisible

#### Scenario: Guest procfs cannot be made writable
- **WHEN** a process in the opted-in view attempts to remount procfs or write guest kernel controls
- **THEN** the attempts fail and the boot guest control plane remains inaccessible through that view
