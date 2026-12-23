# sdk-bundled-engine Specification

## Purpose

Let the SDKs run Nestlet with nothing installed on the machine: a versioned engine directory (host, QEMU, passt, ext4 tools, firmware, guest assets) that the host uses on its own, found by the SDKs only after the host the system provides.

## Requirements

### Requirement: The engine holds everything a host needs
The engine SHALL hold the static `nestletd`, `qemu-system-x86_64`, `qemu-img`, `passt`, `virtiofsd`, `mkfs.ext4` and `debugfs` in `bin/`, OVMF firmware in `firmware/`, QEMU option ROMs in `share/qemu/`, versioned guest assets in `guest/`, and `NOTICE` and `SOURCES.txt`. With only the engine and `/dev/kvm`, a host SHALL run image machines and supported directory mounts.

#### Scenario: Empty PATH
- **WHEN** a host started with `--engine` runs with an empty `PATH` and no installed assets, firmware, QEMU or virtiofsd
- **THEN** it starts an image machine and runs a command with a registered directory mounted

#### Scenario: Incomplete engine
- **WHEN** the engine lacks a program or the firmware
- **THEN** the host exits at start with an error naming the missing file and the engine directory, and takes nothing from the system instead

### Requirement: The host prefers the engine it is given
`nestletd --engine DIR` and `NESTLET_ENGINE=DIR` SHALL make the host take its programs, firmware and guest assets from `DIR` and from nowhere else; an incomplete engine SHALL be refused. A path set in `host.json` SHALL still take precedence for a program. Without either, the host SHALL behave as before.

#### Scenario: Engine and system install
- **WHEN** QEMU is on `PATH` and a host is also given an engine
- **THEN** the host runs the engine's QEMU

#### Scenario: Explicit path
- **WHEN** `host.json` names a `qemu` and a host is also given an engine
- **THEN** the host runs the named `qemu`

#### Scenario: No engine
- **WHEN** a host starts without `--engine` and `NESTLET_ENGINE`
- **THEN** it resolves everything as in an install without an engine

### Requirement: Engine assets are verified
The host SHALL check the guest assets of an engine against the digests compiled into it, as for installed assets, and SHALL refuse an engine whose assets differ.

#### Scenario: Tampered asset
- **WHEN** an engine's `guest/kernel` differs from the digest compiled into the host
- **THEN** the host exits at start naming the file and does not boot a machine

### Requirement: Third-party programs ship with their licenses and sources
Each engine SHALL contain a `NOTICE` with the license text of every program it redistributes and a `SOURCES.txt` giving, for each, the upstream version, source URL and SHA-256 and any patch. The release SHALL carry those source archives.

#### Scenario: Source reference
- **WHEN** a user reads `SOURCES.txt` of an engine
- **THEN** each GPL program lists the source archive of the same release that built it

### Requirement: SDKs use version-matched embedded artifacts
Every SDK SHALL resolve a matching Rust binding, QEMU and required helpers, firmware and guest assets from SDK installation/build artifacts without requiring `nestletd`, a system installation, a first-use engine download or a persistent engine cache. An incompatible, missing or corrupt artifact SHALL be refused before VM startup. Existing standalone host-engine and third-party notice/source requirements remain applicable to the separately distributed external host engine.

#### Scenario: Offline embedded startup
- **WHEN** the SDK and its matched artifacts are installed, an image is available in the data directory or explicitly loaded, and the network is unavailable
- **THEN** the embedded runtime can start the image without downloading or installing a daemon

#### Scenario: Go application deployment
- **WHEN** a Go application is built with its embedded SDK and deployed without a Go toolchain or Nestlet installation
- **THEN** its included matching runtime artifacts are available without downloading them on first use

#### Scenario: Python installation
- **WHEN** the Python package for Linux x86-64 is installed
- **THEN** it contains the engine of the pinned host release with its `NOTICE` and `SOURCES.txt`, and the runtime library of the same release

#### Scenario: Artifact mismatch
- **WHEN** an embedded runtime or guest asset does not match the SDK's expected version, architecture or digest
- **THEN** startup fails without executing the mismatched artifact or contacting a system host
