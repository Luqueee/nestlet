## ADDED Requirements

### Requirement: The engine is published with each release
Each release `v<version>` SHALL carry `nestlet-engine-<version>-x86_64-linux.tar.zst`, its SHA-256 in a `.sha256` file and a build attestation, built from the release's commit, together with the source archives of the third-party programs it holds. The same sources, lockfile and toolchain SHALL give the same bytes.

#### Scenario: Release files
- **WHEN** a release is created
- **THEN** it holds the engine, its checksum and the source archives next to the host tarball

#### Scenario: Same sources, same engine
- **WHEN** the engine is built twice from the same commit in different directories
- **THEN** the two files are byte-identical

### Requirement: The host takes an engine directory
The host SHALL accept `--engine DIR` and `NESTLET_ENGINE`. When given, the directory SHALL be the first place it looks for programs, firmware and guest assets, and it SHALL NOT write into it.

#### Scenario: Read-only engine
- **WHEN** the engine directory is read-only
- **THEN** the host starts and runs a machine
