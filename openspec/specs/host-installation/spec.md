# host-installation Specification

## Purpose

Install and run Nestlet on a Linux user account with one command and no configuration: guest assets verified against digests pinned in the binary, standard paths, and a socket-activated user daemon that the CLI and SDKs reach without knowing how it was started.

## Requirements

### Requirement: Socket-activated user daemon
The host SHALL run as a systemd user service started by socket activation on `$XDG_RUNTIME_DIR/nestlet/host.sock`, without root. Given a socket by systemd (`LISTEN_PID` equals its process ID, one descriptor in `LISTEN_FDS`), it SHALL serve on it, reject a descriptor that is not a Unix stream socket, and keep refusing peers that are not the host's user.

#### Scenario: First connection starts the host
- **WHEN** the socket unit is active, the service is stopped and a client connects to the standard socket
- **THEN** systemd starts the service, the host serves the queued connection and no other process was started by the client

#### Scenario: Another user through the activated socket
- **WHEN** a process of another user reaches the activated socket
- **THEN** the host closes the connection without serving a request

#### Scenario: Invalid inherited descriptor
- **WHEN** the passed descriptor is not a Unix stream socket or `LISTEN_PID` is not the host's process ID
- **THEN** the host does not serve it and reports the reason on its log

### Requirement: Foreground host remains
The foreground `nestlet-host` SHALL remain available for debugging and systems without systemd. It SHALL bind the standard or configured socket with the existing directory and socket modes and SHALL refuse to bind over a socket that systemd holds.

#### Scenario: Foreground host
- **WHEN** a user runs `nestlet-host` in a terminal without systemd
- **THEN** it binds the standard socket (or the configured one) with the existing directory and socket modes and serves until stopped

#### Scenario: Socket held by systemd
- **WHEN** the socket unit is active and a user runs a foreground host on the same path
- **THEN** the foreground host refuses to bind and says systemd holds the socket

### Requirement: Standard locations
Host, CLI and SDKs SHALL agree without configuration on: socket `$XDG_RUNTIME_DIR/nestlet/host.sock`; guest assets `$XDG_DATA_HOME/nestlet/guest/<version>/`, then `share/nestlet/guest/<version>/` next to the binary; state under `$XDG_STATE_HOME/nestlet/`; optional configuration `$XDG_CONFIG_HOME/nestlet/host.json`. `<version>` is the host binary's version; XDG fallbacks are the usual `$HOME` subdirectories.

#### Scenario: Defaults resolve without configuration
- **WHEN** a host starts with no configuration file and no overrides
- **THEN** it uses the locations above and creates the state directory with mode 0700

#### Scenario: Assets of another version
- **WHEN** only assets for a different version are installed
- **THEN** the host does not use them and reports that assets for its own version are missing and that `nestlet setup` installs them

### Requirement: One-command setup
`nestlet setup` SHALL, without root, check `/dev/kvm` access, find OVMF firmware, download the guest assets (kernel, initramfs, boot image, blank disk) for its own version into the standard location, install and enable the user units, and report what is missing. It SHALL be safe to rerun and the only place that downloads assets. Each file SHALL match the SHA-256 compiled into the binary before it is moved into place.

#### Scenario: Fresh user
- **WHEN** a user without any Nestlet files runs `nestlet setup` on a host with `/dev/kvm`, QEMU and OVMF installed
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
- **THEN** setup says so and names `nestlet setup --linger` and `loginctl enable-linger`; without the flag it does not run it

#### Scenario: Linger requested
- **WHEN** setup runs with `--linger`
- **THEN** it runs `loginctl enable-linger` and reports linger as enabled, or, if the system refuses, reports the error and the manual command and exits nonzero

### Requirement: Guest assets have one source
Guest asset paths SHALL NOT be named by CLI flags, SDK options or the host configuration. The host SHALL resolve them only from the standard locations.

#### Scenario: Former assets section
- **WHEN** a host configuration contains an `assets` section
- **THEN** the host rejects it, starts nothing and names `nestlet setup` as the replacement

### Requirement: Optional host configuration
The host SHALL start with no configuration file, applying a default to every field. The file is for the operator of a shared host: limits, bridges, NAT (allowed by default), registries, build, tool and firmware overrides and the store location. Machines SHALL always be served; the former `system` fields are top-level. A present file SHALL be validated strictly: unknown, removed and former fields SHALL be rejected naming the replacement. The CLI and SDKs SHALL NOT read it.

#### Scenario: No file
- **WHEN** the host starts with no configuration file
- **THEN** it serves machines with the documented defaults, pulling allowed from Docker Hub only, no bridges, NAT allowed (needs passt) and no build

#### Scenario: Operator limits
- **WHEN** the file sets `max_machines` and `registries`
- **THEN** those values apply and every other field keeps its default

#### Scenario: Removed fields
- **WHEN** the file contains `images`, `default_image`, `default_shell` or a `system` section
- **THEN** the host rejects it, names the replacement for each and starts nothing

#### Scenario: Invalid present file
- **WHEN** the file exists but is not valid
- **THEN** the host fails to start instead of falling back to defaults

### Requirement: Host stops cleanly
The host SHALL treat SIGTERM, SIGINT and SIGHUP as a request to stop, in the foreground and under socket activation: it SHALL stop accepting connections and machine starts, destroy its machines within a bound, and exit 0 only when none of their processes is left. The service unit written by `nestlet setup` SHALL signal the host alone first (`KillMode=mixed`) and allow it a stop timeout longer than that bound before systemd kills the remaining processes.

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
- **WHEN** `nestlet setup` writes the service unit, including on a rerun over an older unit
- **THEN** the unit has `KillMode=mixed` and a `TimeoutStopSec` above the host's shutdown bound

### Requirement: Binaries are published with each release
Each release `v<version>` SHALL carry `nestlet-<version>-x86_64-linux-musl.tar.gz`, holding the statically linked `nestlet` and `nestlet-host` for Linux x86-64 at `bin/`, its SHA-256 in `nestlet-<version>-x86_64-linux-musl.tar.gz.sha256` and `install.sh`, next to the guest assets. The tarball SHALL be reproducible: the same sources, lockfile and toolchain give the same bytes. The tag SHALL equal `v` plus the version of the crates, or the release is not created.

#### Scenario: Static binaries
- **WHEN** the tarball is extracted
- **THEN** `bin/nestlet` and `bin/nestlet-host` are statically linked and `nestlet-host --version` prints the release version

#### Scenario: Same sources, same tarball
- **WHEN** the tarball is built twice from the same commit in different output and scratch directories
- **THEN** the two files are byte-identical

#### Scenario: Tag and version differ
- **WHEN** a tag `v0.9.0` is pushed while the crates are at 0.2.0
- **THEN** the workflow fails before anything is published

### Requirement: Install script verifies downloads
`install.sh` SHALL run with a POSIX `sh`, refuse any system but Linux x86-64 with a message naming it, download the tarball and checksum of `NESTLET_VERSION` (the latest release when unset), install nothing when the SHA-256 differs, install `nestlet` and `nestlet-host` into `${NESTLET_INSTALL_DIR:-$HOME/.local/bin}`, warn when that directory is not on `PATH` and end by telling the user to run `nestlet setup`.

#### Scenario: Successful install
- **WHEN** the script runs on Linux x86-64 with a reachable release
- **THEN** both binaries are in the install directory, executable, and the script prints `run: nestlet setup`

#### Scenario: Digest mismatch
- **WHEN** the downloaded tarball does not match its `.sha256` file
- **THEN** the script exits nonzero, names the mismatch and leaves the install directory untouched

#### Scenario: Unsupported system
- **WHEN** the script runs on another operating system or architecture
- **THEN** it exits nonzero before downloading anything and says what it found

### Requirement: One command prepares a host release
`bun run release:prepare host <version>` SHALL set every crate in `crates/` and every `=` pin between them to `<version>`, update `Cargo.lock`, set the version of `guest-assets.json`, and rebuild, repin and check the guest assets. It SHALL refuse, before changing any file, a version that is not `X.Y.Z` or not greater than the current one, and a crate that is not at the current version.

#### Scenario: Prepared release
- **WHEN** the owner runs `release:prepare host 0.2.4` with the crates at 0.2.3
- **THEN** every crate and pin is at 0.2.4, `guest-assets.json` names 0.2.4 with the digests of the rebuilt assets, and `guest:check` passes

#### Scenario: Version not greater
- **WHEN** the owner runs `release:prepare host 0.2.3` with the crates at 0.2.3
- **THEN** it exits nonzero naming both versions and no file changes

### Requirement: Release files carry build provenance
The release job SHALL record signed SLSA build provenance for the four guest assets, the binaries tarball and `install.sh` before uploading them, so that `gh attestation verify FILE --repo Luqueee/nestlet` succeeds for each published file.

#### Scenario: Verifying a downloaded tarball
- **WHEN** a user runs `gh attestation verify` on a tarball downloaded from a release made after this change
- **THEN** it reports provenance from the `guest-assets` workflow at that release's tag

#### Scenario: Attestation fails
- **WHEN** recording the provenance fails
- **THEN** the release job stops before uploading any file

### Requirement: The engine is published with each release
Each release `v<version>` SHALL carry `nestlet-engine-<version>-x86_64-linux.tar.gz`, its SHA-256 in a `.sha256` file and a build attestation, built from the release's commit, together with the source archives of the third-party programs it holds. Every source archive SHALL be checked against a SHA-256 pinned in the repository, the third-party programs SHALL be built in an image pinned by digest, and packing SHALL be deterministic.

#### Scenario: Release files
- **WHEN** a release is created
- **THEN** it holds the engine, its checksum and the source archives next to the host tarball

#### Scenario: Pinned inputs
- **WHEN** a source archive does not match its pinned SHA-256
- **THEN** the build fails before compiling anything

#### Scenario: Deterministic packing
- **WHEN** the same third-party programs, host and guest assets are packed twice in different directories
- **THEN** the two archives are byte-identical

### Requirement: The host takes an engine directory
The host SHALL accept `--engine DIR` and `NESTLET_ENGINE`. When given, the directory SHALL be the first place it looks for programs, firmware and guest assets, and it SHALL NOT write into it.

#### Scenario: Read-only engine
- **WHEN** the engine directory is read-only
- **THEN** the host starts and runs a machine
