## ADDED Requirements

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
