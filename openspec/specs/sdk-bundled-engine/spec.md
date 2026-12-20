# sdk-bundled-engine Specification

## Purpose

Let the SDKs run Nestlet with nothing installed on the machine: a versioned engine directory (host, QEMU, passt, ext4 tools, firmware, guest assets) that the host uses on its own, found by the SDKs only after the host the system provides.

## Requirements

### Requirement: The engine holds everything a host needs
The engine SHALL be one directory holding the static `nestlet-host`, `qemu-system-x86_64`, `qemu-img`, `passt`, `mkfs.ext4` and `debugfs` in `bin/`, the OVMF firmware in `firmware/`, the QEMU option ROMs in `share/qemu/`, the guest assets of its version in `guest/`, and `NOTICE` and `SOURCES.txt`. With only the engine and `/dev/kvm`, a host SHALL start machines from images.

#### Scenario: Empty PATH
- **WHEN** a host started with `--engine` runs with an empty `PATH` and no installed assets, firmware or QEMU
- **THEN** it starts an image machine and runs a command in it

#### Scenario: Incomplete engine
- **WHEN** the engine lacks a program or the firmware
- **THEN** the host exits at start with an error naming the missing file and the engine directory, and takes nothing from the system instead

### Requirement: The host prefers the engine it is given
`nestlet-host --engine DIR` and `NESTLET_ENGINE=DIR` SHALL make the host take its programs, firmware and guest assets from `DIR` and from nowhere else; an incomplete engine SHALL be refused. A path set in `host.json` SHALL still take precedence for a program. Without either, the host SHALL behave as before.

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

### Requirement: SDKs use the engine last
A client with no `socketPath` SHALL resolve its host as: the standard shared socket, `nestlet-host` on `PATH`, then the engine of its version. A system install SHALL NOT be shadowed by an engine, and an engine SHALL only start the private host of the client that found it. With no engine and no installed host, it SHALL fail with the typed setup error.

#### Scenario: Engine only
- **WHEN** nothing answers on the standard socket, `nestlet-host` is not on `PATH` and the engine is available
- **THEN** the client launches the engine's host as its private host and starts a machine

#### Scenario: System install present
- **WHEN** `nestlet-host` is on `PATH` and the engine is available
- **THEN** the client launches the installed host

#### Scenario: Nothing available
- **WHEN** neither an installed host nor an engine can be found
- **THEN** the first machine call fails with the typed setup error naming `nestlet setup` and the engine

### Requirement: TypeScript finds the engine in an npm package
The TypeScript SDK SHALL declare `@nestlet/engine-linux-x64` as an optional dependency at the exact version of the host it is compatible with, and SHALL find the engine in it without network access. The package SHALL contain the engine files and no install scripts.

#### Scenario: Offline installation
- **WHEN** the project's `node_modules` holds the package and there is no network
- **THEN** a client starts a machine through the engine

#### Scenario: Other platform
- **WHEN** the package is not installed because the platform is not Linux x86-64
- **THEN** the client falls through to the typed setup error

### Requirement: Go downloads the engine once and checks it first
The Go SDK SHALL download its engine on first use into `$XDG_CACHE_HOME/nestlet/engine/<version>/`. It SHALL compare the download's SHA-256 with the digest fixed in the SDK before extracting or running anything, extract into a private directory and rename it into place, and reuse an extracted engine without network access.

#### Scenario: First use
- **WHEN** no engine is cached and the download matches the pinned digest
- **THEN** the engine is extracted atomically and the host starts from it

#### Scenario: Wrong digest
- **WHEN** the downloaded file does not match the pinned digest
- **THEN** nothing is extracted or run and the call fails with an error naming the digest and the URL

#### Scenario: Two first uses at once
- **WHEN** two processes find no cached engine at the same time
- **THEN** both end with a working engine and no partially extracted directory is ever used

#### Scenario: Offline after the first use
- **WHEN** the engine is cached and there is no network
- **THEN** a client starts a machine

### Requirement: Third-party programs ship with their licenses and sources
Each engine SHALL contain a `NOTICE` with the license text of every program it redistributes and a `SOURCES.txt` giving, for each, the upstream version, source URL and SHA-256 and any patch. The release SHALL carry those source archives.

#### Scenario: Source reference
- **WHEN** a user reads `SOURCES.txt` of an engine
- **THEN** each GPL program lists the source archive of the same release that built it
