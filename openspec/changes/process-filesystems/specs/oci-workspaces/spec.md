## MODIFIED Requirements

### Requirement: Minimal guest Linux environment
The agent SHALL enable guest loopback independently of external networking. Workspace processes SHALL have private mounts for a minimal `/dev` and a read-only, nosuid, nodev, noexec procfs with hidepid=2 that shows process and guest-wide entries. `/dev` SHALL hold no block device. The agent SHALL reject unsafe mountpoints and setup failures before execution.

#### Scenario: Offline services
- **WHEN** a process starts without external networking
- **THEN** it can communicate on loopback and use `/dev/null`, `/dev/zero`, `/dev/full`, `/dev/random` and `/dev/urandom` without access to the guest disk devices via that directory

#### Scenario: Restricted process view
- **WHEN** a non-root workspace process reads `/proc`
- **THEN** its process information is available, the processes of other users stay hidden, and a write under `/proc` fails

#### Scenario: System information
- **WHEN** a workspace process reads `/proc/meminfo`, `/proc/cpuinfo`, `/proc/stat` or `/proc/mounts`
- **THEN** it gets the guest's values

#### Scenario: Shared memory, descriptors and terminals
- **WHEN** a workspace process creates a POSIX semaphore, opens `/dev/fd/0` or `/dev/stdout`, or opens a pseudo-terminal
- **THEN** each succeeds, also for a non-root user

#### Scenario: Mount lifecycle
- **WHEN** a workspace process exits and no descendants retain its mounts
- **THEN** the agent can unmount the workspace disk without exporting virtual filesystems

#### Scenario: Invalid mountpoint
- **WHEN** an image provides a symlink or non-directory at `/dev` or `/proc`
- **THEN** setup fails without following the entry or starting the workload

### Requirement: Isolated foreground guest statistics
An explicit trusted-host opt-in MAY run the foreground command within a separate PID namespace with reduced capabilities. It SHALL preserve the required mount protections, hide the guest control agent, and prevent remounting or writing to procfs.

#### Scenario: Guest monitoring tools
- **WHEN** the trusted local host opts in for a compatible foreground workspace and the image has `htop` or `top` installed
- **THEN** the tool starts and reads guest CPU and memory statistics, while processes outside the workspace PID namespace remain invisible

#### Scenario: Guest procfs cannot be made writable
- **WHEN** a process in the opted-in view attempts to remount procfs or write guest kernel controls
- **THEN** the attempts fail and the boot guest control plane remains inaccessible through that view
