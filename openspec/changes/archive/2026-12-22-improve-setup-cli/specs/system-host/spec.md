## MODIFIED Requirements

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

### Requirement: The system model is documented
The operator guide and the SDK documentation SHALL state that a system host runs as root, that any local user can connect unless the operator narrows the socket, that resources are isolated by user id, that the image catalog is shared, and that a guest escape reaches root. They SHALL name the user mode as the alternative.

#### Scenario: A reader looks for the model
- **WHEN** a reader opens the operator guide section on the system host
- **THEN** it names those five points, the per-user limits and `nestlet daemon install --user`
