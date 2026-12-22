# Spec Delta

## MODIFIED Requirements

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

### Requirement: SDKs use the engine last
A client with no `socketPath` SHALL resolve its host as: the standard shared socket, `nestletd` on `PATH`, then the engine of its version. A system install SHALL NOT be shadowed by an engine, and an engine SHALL only start the private host of the client that found it. With no engine and no installed host, it SHALL fail with the typed setup error.

#### Scenario: Engine only
- **WHEN** nothing answers on the standard socket, `nestletd` is not on `PATH` and the engine is available
- **THEN** the client launches the engine's host as its private host and starts a machine

#### Scenario: System install present
- **WHEN** `nestletd` is on `PATH` and the engine is available
- **THEN** the client launches the installed host

#### Scenario: Nothing available
- **WHEN** neither an installed host nor an engine can be found
- **THEN** the first machine call fails with the typed setup error naming `nestlet daemon install` and the engine
