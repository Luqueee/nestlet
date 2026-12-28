# host-installation Specification

## Purpose

Install and run Nestlet on a Linux user account with one command and no configuration: guest assets verified against digests pinned in the binary, standard paths, and a socket-activated user daemon that the CLI and SDKs reach without knowing how it was started.

## Requirements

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

### Requirement: Foreground host remains
The foreground `nestletd` SHALL remain available for debugging and systems without systemd. It SHALL bind the standard or configured socket with the existing directory and socket modes and SHALL refuse to bind over a socket that systemd holds.

#### Scenario: Foreground host
- **WHEN** a user runs `nestletd` in a terminal without systemd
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

### Requirement: Install script verifies downloads
`install.sh` SHALL run with a POSIX `sh`, refuse any system but Linux x86-64 and macOS aarch64 with a message naming it, download that system's archive and checksum of `NESTLET_VERSION` (the latest release when unset), install nothing when the SHA-256 differs, install `nestlet` and `nestletd` into `${NESTLET_INSTALL_DIR:-$HOME/.local/bin}`, warn when that directory is not on `PATH` and end by naming the daemon installation commands of that system.

#### Scenario: Successful install
- **WHEN** the script runs on Linux x86-64 with a reachable release
- **THEN** both binaries are in the install directory, executable, and the script prints `run: nestlet daemon install`

#### Scenario: Successful install on macOS
- **WHEN** the script runs on an Apple Silicon Mac with a reachable release
- **THEN** both commands are in the install directory, the other files of the archive are where the host finds them, and macOS starts the programs without a security prompt

#### Scenario: Digest mismatch
- **WHEN** the downloaded tarball does not match its `.sha256` file
- **THEN** the script exits nonzero, names the mismatch and leaves the install directory untouched

#### Scenario: Unsupported system
- **WHEN** the script runs on another operating system or architecture
- **THEN** it exits nonzero before downloading anything and says what it found

#### Scenario: Release without a macOS archive
- **WHEN** the script runs on a Mac with `NESTLET_VERSION` set to a release from before macOS support
- **THEN** it exits nonzero saying that the release has no macOS build, and installs nothing

### Requirement: One command prepares a host release
`bun run release:prepare host <version>` SHALL set every crate in `crates/` and every `=` pin between them to `<version>`, update `Cargo.lock`, set the version of `guest-assets.json`, and rebuild, repin and check the guest assets. It SHALL refuse, before changing any file, a version that is neither `X.Y.Z` nor `X.Y.Z-dev.N`, one not greater than the current one, and a crate that is not at the current version.

#### Scenario: Prepared release
- **WHEN** the owner runs `release:prepare host 0.2.4` with the crates at 0.2.3
- **THEN** every crate and pin is at 0.2.4, `guest-assets.json` names 0.2.4 with the digests of the rebuilt assets, and `guest:check` passes

#### Scenario: Version not greater
- **WHEN** the owner runs `release:prepare host 0.2.3` with the crates at 0.2.3
- **THEN** it exits nonzero naming both versions and no file changes

#### Scenario: Development versions in order
- **WHEN** the owner prepares 0.7.1-dev.1, 0.7.1-dev.2, 0.7.1-dev.10 and 0.7.1 in turn
- **THEN** each is accepted, and 0.7.1-dev.3 is refused after any later one

### Requirement: Release files carry build provenance
The release job SHALL record signed SLSA build provenance for the four guest assets, the binaries tarball and `install.sh` before uploading them, so that `gh attestation verify FILE --repo tinfra-dev/nestlet` succeeds for each published file.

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

### Requirement: Development releases
A tag `vX.Y.Z-dev.N` SHALL publish the same signed files as a stable release, marked as a prerelease on GitHub. `install.sh` without `NESTLET_VERSION`, the npm engine package and SDK releases SHALL NOT use a development version.

#### Scenario: Published development version
- **WHEN** the tag `v0.7.1-dev.1` is pushed with the crates at 0.7.1-dev.1
- **THEN** the release is a prerelease, `gh attestation verify` accepts its archive, and the latest release is still 0.7.0

#### Scenario: Default installation
- **WHEN** a user runs `install.sh` without a version while 0.7.1-dev.1 is the newest release
- **THEN** it installs 0.7.0

#### Scenario: SDK release from a development host
- **WHEN** the owner runs `release:prepare sdk` with the crates at 0.7.1-dev.1
- **THEN** it is refused before any file changes, asking for a stable host version

### Requirement: Daemon reports its state version
`nestletd --state-version` SHALL print the state database version it writes, as a number, and exit 0 without opening a database, reading configuration or listening on a socket.

#### Scenario: Query without a host
- **WHEN** `nestletd --state-version` runs on a machine without an installed host
- **THEN** it prints the number and creates no file

### Requirement: Signed builds of each branch
Each push to a branch of the repository that changes the programs SHALL produce an archive of `nestlet` and `nestletd` built from that commit, with a build attestation for that branch, kept 30 days. It SHALL NOT create a tag, a release or a package. A branch whose guest files differ from those of its published version SHALL produce no build and say why.

#### Scenario: Push to a branch
- **WHEN** a commit that changes a crate is pushed to `feat/x`
- **THEN** a signed build of that commit exists, and the list of releases and tags is the same as before

#### Scenario: Changed guest files
- **WHEN** the branch changes `guest-assets.json` without a published version that carries those files
- **THEN** the run leaves no build and its summary gives that reason

### Requirement: Branch builds identify their commit
`nestlet --version` and `nestletd --version` of a branch build SHALL print the version followed by `+` and the first eight characters of its commit. Published versions SHALL print the version alone.

#### Scenario: Version of a branch build
- **WHEN** `nestlet --version` runs in a build of commit 1a2b3c4d5e at 0.7.0
- **THEN** it prints `nestlet 0.7.0+1a2b3c4d`

### Requirement: System installation from a branch build
`nestlet daemon install` of a branch build SHALL, before asking for sudo, verify the build of its own branch and commit in place of a release, and install the daemon from it.

#### Scenario: System daemon from a branch
- **WHEN** an unprivileged branch build runs `nestlet daemon install`
- **THEN** sudo only receives the verified archive of that commit

#### Scenario: Expired build
- **WHEN** the build of that commit no longer exists
- **THEN** it fails before asking for sudo and leaves the installed daemon as it was

### Requirement: Complete archives for macOS and Windows
Each stable release SHALL carry one archive for macOS aarch64 and one for Windows x86-64, each with its SHA-256 and signed provenance, holding Nestlet, every program its host runs and the guest files of that version. Installing SHALL need no package manager and no other download. Each archive SHALL include the licenses of its third-party programs, and the release SHALL offer their sources.

#### Scenario: Clean computer
- **WHEN** a supported Mac or Windows computer without QEMU, Homebrew or developer tools installs the archive
- **THEN** `nestlet daemon install` and `nestlet run` work, and the only later downloads are images

#### Scenario: Missing file
- **WHEN** a program or guest file of the archive is missing or belongs to another version
- **THEN** the host does not start, names the file and says to run the installer again

### Requirement: Windows installer
`install.ps1` SHALL run in the PowerShell that Windows 11 includes, without administrator permission. It SHALL refuse any system but Windows x86-64, install nothing when the SHA-256 differs, put `nestlet` on the user's `PATH`, honor `NESTLET_VERSION`, and end by naming `nestlet daemon install`. Run again, it SHALL replace the installed version even while its host runs, after saying that machines will stop.

#### Scenario: Successful install
- **WHEN** a user runs the installer and opens a new terminal
- **THEN** `nestlet --version` prints the installed version

#### Scenario: Digest mismatch
- **WHEN** the downloaded archive does not match its checksum
- **THEN** the installer exits nonzero, names the mismatch and leaves the installed version untouched

#### Scenario: Newer version while the host runs
- **WHEN** the installer runs with a newer version while the host has a kept machine running
- **THEN** it says that the machine will stop, stops the host in order, installs the version and leaves the kept machine listed after `nestlet daemon install`
