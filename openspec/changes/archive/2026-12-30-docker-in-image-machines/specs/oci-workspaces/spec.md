## MODIFIED Requirements

### Requirement: Minimal guest Linux environment
The agent SHALL enable guest loopback independently of external networking. Workspace processes SHALL have private mounts for a minimal `/dev` and a read-only, nosuid, nodev, noexec procfs with hidepid=2 that shows process and guest-wide entries. `/dev` SHALL hold no block device. The image SHALL be the root of that mount namespace. The agent SHALL reject unsafe mountpoints and setup failures before execution.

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

#### Scenario: Joining the mount namespace
- **WHEN** a privileged process joins the mount namespace of a workspace process, as `docker exec` and `nsenter` do
- **THEN** it sees the image's files, not those of the boot guest

## ADDED Requirements

### Requirement: Container engines in x86-64 image machines
The x86-64 guest kernel SHALL provide what Docker Engine needs for overlay2 storage, bridge and overlay networks, published ports and cgroup v2 limits, without loadable modules. The guest asset build SHALL fail when one of these kernel options is not enabled. Nestlet SHALL NOT install, start or configure a container engine.

#### Scenario: Published port
- **WHEN** image root mounts `/sys`, cgroup v2 and a writable `/proc`, starts `dockerd` and runs a container with a port published on `127.0.0.1`
- **THEN** a process in the machine reaches the container through that port

#### Scenario: Resource limits
- **WHEN** a container runs with memory, CPU and PID limits
- **THEN** its cgroup carries them, and exceeding the memory limit ends the container

#### Scenario: Missing kernel option
- **WHEN** the kernel configuration drops one of the required options
- **THEN** the guest asset build fails
