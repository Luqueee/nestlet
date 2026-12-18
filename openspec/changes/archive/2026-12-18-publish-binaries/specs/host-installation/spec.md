## ADDED Requirements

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
