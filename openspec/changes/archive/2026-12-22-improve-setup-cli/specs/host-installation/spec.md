# Spec Delta

## MODIFIED Requirements

### Requirement: Foreground host remains
The foreground `nestletd` SHALL remain available for debugging and systems without systemd. It SHALL bind the standard or configured socket with the existing directory and socket modes and SHALL refuse to bind over a socket that systemd holds.

#### Scenario: Foreground host
- **WHEN** a user runs `nestletd` in a terminal without systemd
- **THEN** it binds the standard socket (or the configured one) with the existing directory and socket modes and serves until stopped

#### Scenario: Socket held by systemd
- **WHEN** the socket unit is active and a user runs a foreground host on the same path
- **THEN** the foreground host refuses to bind and says systemd holds the socket

### Requirement: Binaries are published with each release
Each release `v<version>` SHALL carry `nestlet-<version>-x86_64-linux-musl.tar.gz`, holding the statically linked `nestlet` and `nestletd` for Linux x86-64 at `bin/`, its SHA-256 in `nestlet-<version>-x86_64-linux-musl.tar.gz.sha256` and `install.sh`, next to the guest assets. The tarball SHALL be reproducible: the same sources, lockfile and toolchain give the same bytes. The tag SHALL equal `v` plus the version of the crates, or the release is not created.

#### Scenario: Static binaries
- **WHEN** the tarball is extracted
- **THEN** `bin/nestlet` and `bin/nestletd` are statically linked and `nestletd --version` prints the release version

#### Scenario: Same sources, same tarball
- **WHEN** the tarball is built twice from the same commit in different output and scratch directories
- **THEN** the two files are byte-identical

#### Scenario: Tag and version differ
- **WHEN** a tag `v0.9.0` is pushed while the crates are at 0.2.0
- **THEN** the workflow fails before anything is published

### Requirement: Standard locations
Host, CLI and SDKs SHALL agree without configuration on: socket `$XDG_RUNTIME_DIR/nestlet/host.sock`; guest assets `$XDG_DATA_HOME/nestlet/guest/<version>/`, then `share/nestlet/guest/<version>/` next to the binary; state under `$XDG_STATE_HOME/nestlet/`; optional configuration `$XDG_CONFIG_HOME/nestlet/host.json`. `<version>` is the host binary's version; XDG fallbacks are the usual `$HOME` subdirectories.

#### Scenario: Defaults resolve without configuration
- **WHEN** a host starts with no configuration file and no overrides
- **THEN** it uses the locations above and creates the state directory with mode 0700

#### Scenario: Assets of another version
- **WHEN** only assets for a different version are installed
- **THEN** the host does not use them and reports that assets for its own version are missing and that `nestlet daemon install` installs them


### Requirement: One-command setup
`nestlet daemon install` SHALL install the system host by default; `--user` SHALL select the unprivileged user host. It SHALL check prerequisites, install version-matched guest assets and corresponding units, be safe to rerun, and remain the only CLI operation that downloads assets. Each asset SHALL match its compiled-in SHA-256 before installation.
#### Scenario: Fresh user
- **WHEN** a user runs `nestlet daemon install --user` with required prerequisites
- **THEN** verified assets and user units are installed and the user socket is active
#### Scenario: Digest mismatch
- **WHEN** an asset does not match its pinned SHA-256
- **THEN** installation fails nonzero, removes temporary files, names the file and leaves a previous installation unchanged
#### Scenario: Repeated setup
- **WHEN** installation is repeated in the same scope
- **THEN** verified assets are reused and units brought to their current definition
#### Scenario: Missing prerequisite
- **WHEN** KVM, firmware or QEMU is unavailable
- **THEN** the command names missing prerequisites and remedies and does not claim success
#### Scenario: Lingering
- **WHEN** a user service would stop at logout without lingering
- **THEN** the command describes this and names `nestlet daemon install --user --linger` and `loginctl enable-linger`, without running either implicitly
#### Scenario: Linger requested
- **WHEN** `--user --linger` is supplied
- **THEN** it requests linger explicitly and reports success or the error and manual command with a nonzero exit
#### Scenario: Invalid linger scope
- **WHEN** `--linger` is used without `--user`
- **THEN** the command rejects the request without installing system units


### Requirement: Guest assets have one source
Guest asset paths SHALL NOT be named by CLI flags, SDK options or the host configuration. The host SHALL resolve them only from the standard locations.

#### Scenario: Former assets section
- **WHEN** a host configuration contains an `assets` section
- **THEN** the host rejects it, starts nothing and names `nestlet daemon install` as the replacement


### Requirement: Host stops cleanly
The host SHALL treat SIGTERM, SIGINT and SIGHUP as a request to stop, in the foreground and under socket activation: it SHALL stop accepting connections and machine starts, destroy its machines within a bound, and exit 0 only when none of their processes is left. The service unit written by `nestlet daemon install` SHALL signal the host alone first (`KillMode=mixed`) and allow it a stop timeout longer than that bound before systemd kills the remaining processes.

#### Scenario: Stop with machines running
- **WHEN** the host receives SIGTERM while machines run
- **THEN** every machine is destroyed, no QEMU process of the host remains and the host exits 0

#### Scenario: Stop during a start
- **WHEN** the host receives SIGTERM while a machine is starting
- **THEN** the start fails, no QEMU process of the host remains and the host exits 0

#### Scenario: Stop that does not finish
- **WHEN** a machine is not destroyed within the bound or a second signal arrives
- **THEN** the host kills what is left, says so on its log and exits nonzero

#### Scenario: Units stop the host cleanly
- **WHEN** `nestlet daemon install` writes the service unit, including on a rerun over an older unit
- **THEN** the unit has `KillMode=mixed` and a `TimeoutStopSec` above the host's shutdown bound


### Requirement: Install script verifies downloads
`install.sh` SHALL run with a POSIX `sh`, refuse any system but Linux x86-64 with a message naming it, download the tarball and checksum of `NESTLET_VERSION` (the latest release when unset), install nothing when the SHA-256 differs, install `nestlet` and `nestletd` into `${NESTLET_INSTALL_DIR:-$HOME/.local/bin}`, warn when that directory is not on `PATH` and end by naming both system and user daemon installation commands.

#### Scenario: Successful install
- **WHEN** the script runs on Linux x86-64 with a reachable release
- **THEN** both binaries are in the install directory, executable, and the script prints `run: nestlet daemon install`

#### Scenario: Digest mismatch
- **WHEN** the downloaded tarball does not match its `.sha256` file
- **THEN** the script exits nonzero, names the mismatch and leaves the install directory untouched

#### Scenario: Unsupported system
- **WHEN** the script runs on another operating system or architecture
- **THEN** it exits nonzero before downloading anything and says what it found
