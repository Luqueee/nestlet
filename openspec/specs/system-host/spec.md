# system-host Specification

## Purpose

Define the host that serves every local user of a machine: how it runs, whose resources are whose, and how the CLI finds it.

## Requirements

### Requirement: A system host is started explicitly
`nestletd --system` SHALL run the host as a system host and SHALL refuse to start unless it runs as root. A system host SHALL ignore `XDG_*` and `HOME`, SHALL read its optional configuration only from `/etc/nestlet/host.json` and SHALL refuse a configuration that root does not own or that another user can write. Without `--system` the host is a user host, whoever runs it.

#### Scenario: Not root
- **WHEN** a non-root user runs `nestletd --system`
- **THEN** it starts nothing and says a system host must run as root

#### Scenario: Environment of the caller
- **WHEN** root starts `nestletd --system` from `sudo` with `XDG_STATE_HOME` pointing into a user's home
- **THEN** the host uses the system locations and nothing under that home

#### Scenario: Configuration another user can write
- **WHEN** `/etc/nestlet/host.json` is writable by a user other than root
- **THEN** the host fails to start and names the file and the problem

### Requirement: System locations
A system host SHALL use the socket `/run/nestlet/host.sock` in a directory owned by root with mode 0755; the state (store, cache, database) under `/var/lib/nestlet/` with mode 0700; guest assets under `/var/lib/nestlet/guest/<version>/`; and the optional configuration `/etc/nestlet/host.json`. `<version>` is the host binary's version.

#### Scenario: Defaults without configuration
- **WHEN** a system host starts with no configuration file
- **THEN** it creates the state directory with mode 0700 and serves on the system socket

#### Scenario: Assets of another version
- **WHEN** only assets of a different version are installed
- **THEN** the host does not use them and reports that `nestlet daemon install` installs them

### Requirement: Any local user connects
The socket of a system host SHALL have mode 0666. The host SHALL read the user id of each connection's peer, SHALL serve every connection whose credentials it can read, SHALL close one whose credentials it cannot read and SHALL treat the user id as the caller for the life of the connection. An operator MAY narrow access with the mode and group of the socket unit.

#### Scenario: Ordinary user
- **WHEN** a user without privileges connects to the system socket
- **THEN** its requests are served as that user

#### Scenario: Unreadable credentials
- **WHEN** a connection arrives whose peer credentials cannot be read
- **THEN** the host closes it without serving a request

#### Scenario: Operator narrows the socket
- **WHEN** the socket unit is overridden to mode 0660 with group `nestlet`
- **THEN** a user outside that group cannot connect and members are served as themselves

### Requirement: Resources belong to their creator
A system host SHALL record the caller's user id on every machine, snapshot, volume and sealed disk it creates, and the owner SHALL survive a host restart. A disk the operator imported belongs to no one and is everyone's. A call that names one of these resources SHALL resolve it among the caller's own and otherwise fail as not found, exactly as for a resource that does not exist. Root SHALL NOT be treated differently from another user.

#### Scenario: Another user's machine by ID
- **WHEN** a user addresses the ID of a machine another user created
- **THEN** the call fails as not found, identically to an ID that never existed

#### Scenario: Kept machine after a restart
- **WHEN** the host restarts and adopts a kept machine
- **THEN** only the user who created it can list, start or delete it

#### Scenario: Sealed disk
- **WHEN** a user seals a disk and another user opens it or starts a machine from it
- **THEN** the call fails as not found and the owner's own calls succeed

### Requirement: Lists and names are per user
List calls SHALL return only the caller's resources. Names of machines, volumes and snapshots, and request IDs, SHALL be scoped per owner, so two users may use the same one.

#### Scenario: Listing
- **WHEN** two users have machines and one of them lists machines
- **THEN** only that user's machines are returned

#### Scenario: Same name, two users
- **WHEN** two users create a machine or a volume with the same name
- **THEN** both succeed and each name resolves to its creator's resource

#### Scenario: Name that is not a name
- **WHEN** a user creates a volume or machine whose name contains a path separator or `..`
- **THEN** the call fails as an invalid argument and nothing is created or touched on disk

### Requirement: Images are shared and their tags owned
A system host SHALL keep one image catalog. Every user SHALL list, inspect and run every image. A tag created by loading, building, publishing or tagging SHALL belong to its creator and SHALL move or be removed only by its owner or root. A tag created by a pull SHALL belong to root. A digest SHALL be removed, and unused images pruned, only by root.

#### Scenario: Run another user's image
- **WHEN** one user builds `team/app:1` and another starts a machine from it
- **THEN** the machine starts

#### Scenario: Taking over a tag
- **WHEN** a user builds or loads an image with a tag that another user owns
- **THEN** the call fails as permission denied and the tag is unchanged

#### Scenario: Rebuilding one's own tag
- **WHEN** a user builds an image again under a tag that user owns
- **THEN** the tag moves to the new image

#### Scenario: Prune by a user
- **WHEN** a user other than root prunes images
- **THEN** the call fails as permission denied and no image is removed

#### Scenario: Pull refreshes a tag
- **WHEN** a user pulls a reference whose tag already exists
- **THEN** the tag points to the registry's content and belongs to root

### Requirement: Limits per user
A system host SHALL accept optional `max_machines_per_user` and `volume_quota_bytes_per_user` in its configuration and SHALL count each user's own machines and volume bytes against them, on top of the host-wide `max_machines` and `volume_quota_bytes`. Both are unset by default.

#### Scenario: One user at the limit
- **WHEN** a user holds `max_machines_per_user` machines and starts another
- **THEN** the call fails as resource exhausted and another user's start is unaffected

### Requirement: System setup
`nestlet daemon install` SHALL install a system host. Without root it SHALL request sudo for a verified release (see `daemon-cli`). As root it SHALL check `/dev/kvm`, QEMU and OVMF, copy the `nestletd` found next to it to `/usr/local/libexec/nestlet/nestletd` as a root-owned file in root-owned directories, install the guest assets under `/var/lib/nestlet/guest/<version>/` after checking each SHA-256, and enable the units. It SHALL be safe to rerun.

#### Scenario: Fresh machine
- **WHEN** root runs `nestlet daemon install` on a host with `/dev/kvm`, QEMU and OVMF
- **THEN** the units are active, and an ordinary user then runs `nestlet run -it alpine /bin/sh` with no other step

#### Scenario: Without root
- **WHEN** a user without privileges runs `nestlet daemon install`
- **THEN** it verifies the matching release and requests sudo, and changes nothing when that fails

#### Scenario: Binary in a user's directory
- **WHEN** root runs a `nestlet` that lives under a user's home
- **THEN** the unit runs the root-owned copy and a later change to the original does not affect the running host

#### Scenario: Digest mismatch
- **WHEN** a downloaded asset does not match its pinned SHA-256
- **THEN** setup installs nothing, removes its temporary files and exits nonzero naming the file

#### Scenario: Repeated setup
- **WHEN** setup runs again over an installation of an older version
- **THEN** the binary, assets and units are at the current version and the socket is active

### Requirement: System units
Setup SHALL write `nestletd.socket` and `nestletd.service` in `/etc/systemd/system`. The service SHALL run the copied host with `--system`, with `KillMode=mixed` and a stop timeout above the host's shutdown bound. The socket SHALL listen on `/run/nestlet/host.sock` with mode 0666 and the directory mode 0755.

#### Scenario: First connection starts the host
- **WHEN** the service is stopped and a user connects to the system socket
- **THEN** systemd starts the host and it serves the queued connection

#### Scenario: Stop
- **WHEN** the service is stopped while machines run
- **THEN** the host destroys them within its bound and exits 0

### Requirement: The standard socket
The CLI's standard socket SHALL be `/run/nestlet/host.sock` when a host answers there and otherwise `$XDG_RUNTIME_DIR/nestlet/host.sock`.

#### Scenario: Only a user host
- **WHEN** nothing answers on the system socket and a user host answers on the user socket
- **THEN** the CLI uses the user host

### Requirement: Clients try the system host first
The CLI SHALL try `/run/nestlet/host.sock` before the user socket. It SHALL use the system socket only when it and its directory are owned by root and cannot be changed by others, and otherwise SHALL refuse it and say why. The SDKs SHALL NOT discover a host: they run an embedded runtime unless the application names a socket (see `sdk-embedded-runtime`).

#### Scenario: System host answers
- **WHEN** a system host answers and a user host also exists
- **THEN** the CLI uses the system host and starts no process

#### Scenario: Planted socket
- **WHEN** the system socket is owned by a user other than root
- **THEN** the CLI does not connect to it and says why

#### Scenario: Private host
- **WHEN** an application starts a default SDK client while a system host answers
- **THEN** the client runs its own embedded runtime and does not contact the system host

### Requirement: The system model is documented
The operator guide and the SDK documentation SHALL state that a system host runs as root, that any local user can connect unless the operator narrows the socket, that resources are isolated by user id, that the image catalog is shared, and that a guest escape reaches root. They SHALL name the user mode as the alternative.

#### Scenario: A reader looks for the model
- **WHEN** a reader opens the operator guide section on the system host
- **THEN** it names those five points, the per-user limits and `nestlet daemon install --user`
