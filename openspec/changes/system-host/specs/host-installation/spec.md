## MODIFIED Requirements

### Requirement: Socket-activated user daemon
A user host SHALL run as a systemd user service started by socket activation on `$XDG_RUNTIME_DIR/nestlet/host.sock`, without root. Given a socket by systemd (`LISTEN_PID` equals its process ID, one descriptor in `LISTEN_FDS`), it SHALL serve on it, reject a descriptor that is not a Unix stream socket, and keep refusing peers that are not the host's user.

#### Scenario: First connection starts the host
- **WHEN** the socket unit is active, the service is stopped and a client connects to the standard socket
- **THEN** systemd starts the service, the host serves the queued connection and no other process was started by the client

#### Scenario: Another user through the activated socket
- **WHEN** a process of another user reaches the activated socket
- **THEN** the host closes the connection without serving a request

#### Scenario: Invalid inherited descriptor
- **WHEN** the passed descriptor is not a Unix stream socket or `LISTEN_PID` is not the host's process ID
- **THEN** the host does not serve it and reports the reason on its log

### Requirement: Standard locations
The user host, the CLI and the SDKs SHALL agree without configuration on: socket `$XDG_RUNTIME_DIR/nestlet/host.sock`; guest assets `$XDG_DATA_HOME/nestlet/guest/<version>/`, then `share/nestlet/guest/<version>/` next to the binary; state under `$XDG_STATE_HOME/nestlet/`; optional configuration `$XDG_CONFIG_HOME/nestlet/host.json`. `<version>` is the host binary's version. XDG fallbacks are the usual `$HOME` subdirectories.

#### Scenario: Defaults resolve without configuration
- **WHEN** a host starts with no configuration file and no overrides
- **THEN** it uses the locations above and creates the state directory with mode 0700

#### Scenario: Assets of another version
- **WHEN** only assets for a different version are installed
- **THEN** the host does not use them and reports that assets for its own version are missing and that `nestlet setup` installs them

### Requirement: One-command setup
`nestlet setup --user` SHALL, without root, check `/dev/kvm` access, find OVMF firmware, download the guest assets (kernel, initramfs, boot image, blank disk) for its own version into the standard location, install and enable the user units, and report what is missing. It SHALL be safe to rerun. `nestlet setup`, in either mode, SHALL be the only place that downloads assets. Each file SHALL match the SHA-256 compiled into the binary before it is moved into place.

#### Scenario: Fresh user
- **WHEN** a user without any Nestlet files runs `nestlet setup --user` on a host with `/dev/kvm`, QEMU and OVMF installed
- **THEN** the assets and units are installed, the socket unit is active and `nestlet run -it alpine /bin/sh` works with no other step

#### Scenario: Digest mismatch
- **WHEN** a downloaded file does not match its pinned SHA-256
- **THEN** setup installs nothing, removes its temporary files, leaves a previous installation unchanged and exits nonzero naming the file

#### Scenario: Repeated setup
- **WHEN** setup runs on a host where it already completed
- **THEN** verified assets are not downloaded again, the units are brought to the current definition and the command succeeds

#### Scenario: Missing prerequisite
- **WHEN** `/dev/kvm` is not accessible, OVMF is not found or QEMU is not on `PATH`
- **THEN** setup names each missing prerequisite and the usual remedy, and does not claim success

#### Scenario: Lingering
- **WHEN** the user's systemd instance would stop at logout
- **THEN** setup says so and names `nestlet setup --user --linger` and `loginctl enable-linger`; without the flag it does not run it

#### Scenario: Linger requested
- **WHEN** setup runs with `--linger`
- **THEN** it runs `loginctl enable-linger` and reports linger as enabled, or, if the system refuses, reports the error and the manual command and exits nonzero
