# Spec Delta

## ADDED Requirements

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

## MODIFIED Requirements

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
