# host-installation

## ADDED Requirements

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

## MODIFIED Requirements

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
