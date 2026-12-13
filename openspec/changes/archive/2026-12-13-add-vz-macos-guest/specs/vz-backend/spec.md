## MODIFIED Requirements

### Requirement: VZ backend selection
Host configuration SHALL select the VZ backend with `{"kind": "vz", "helper": <absolute path>}` and MAY set `"guest"` to `"linux"` (the default) or `"macos"`; `"macos"` SHALL also set `"bundle"` to an absolute path. The host SHALL reject that selection on a host that is not macOS on aarch64, SHALL reject a missing or non-executable helper, an unknown guest, a macOS guest without a bundle and a bundle with a Linux guest, naming the problem, before any instance resource is created.

#### Scenario: Valid selection
- **WHEN** the host configuration names the VZ backend with an executable helper on macOS aarch64 and no guest
- **THEN** the host uses that backend for every workspace and its guest platform is Linux aarch64

#### Scenario: macOS guest selection
- **WHEN** the configuration sets `"guest": "macos"` with an absolute bundle path on macOS aarch64
- **THEN** the host uses that backend for every workspace and its guest platform is macOS aarch64

#### Scenario: Wrong host or helper
- **WHEN** the selection is used on another operating system or architecture, or the helper path is relative, missing or not executable, or the guest is unknown, or a macOS guest has no bundle, or a Linux guest has one
- **THEN** the host rejects the configuration and starts nothing

### Requirement: Backend declares guest platform and console
Each backend SHALL declare its guest platform and, where the guest has one, the guest kernel console device. The host SHALL take the workspace platform and the kernel console argument from the selected backend and SHALL NOT assume Linux x86-64 or `ttyS0`; a backend that declares no console SHALL NOT receive a kernel command line.

#### Scenario: QEMU unchanged
- **WHEN** the QEMU backend is selected
- **THEN** the guest platform is Linux x86-64 and the kernel command line uses `console=ttyS0` as before

#### Scenario: VZ guest
- **WHEN** the VZ backend is selected with a Linux guest
- **THEN** the guest platform is Linux aarch64 and the kernel command line uses the console the backend declares

#### Scenario: VZ macOS guest
- **WHEN** the VZ backend is selected with a macOS guest
- **THEN** the guest platform is macOS aarch64 and no kernel command line is built

### Requirement: Declared capabilities are truthful
The VZ backend SHALL declare its single guest platform (Linux aarch64 or macOS aarch64), no user-mode network and no host forwarding. A request for networking or host forwards SHALL fail before any instance resource is created, naming the backend and the missing capability.

#### Scenario: Network requested
- **WHEN** a workspace requests networking or host forwards on VZ
- **THEN** start fails naming `vz` and the missing capability and no instance directory exists afterwards

#### Scenario: Conformance skip
- **WHEN** the conformance suite runs against VZ
- **THEN** network and forwarding cases are reported as skipped with the missing capability

### Requirement: Explicit non-support of unproven features
Documentation and capability declarations SHALL NOT claim for VZ: networking, state save or restore, a minimum macOS version, performance, or any security property, until each is established by a documented run on Apple Silicon. The macOS guest SHALL be claimed only as the `macos-guest` capability bounds it.

#### Scenario: Documentation review
- **WHEN** the VZ backend documentation is read
- **THEN** it lists exactly which scenarios were run on which macOS version and hardware and states that everything else is untested

### Requirement: Backend conformance on VZ
The VZ backend SHALL be registered for the shared conformance suite and be selectable with `NESTLET_TEST_BACKEND=vz`, with the macOS guest selected by naming a bundle in the test environment. It SHALL be treated as supported only when every lifecycle case and every guest case for its declared capabilities pass on macOS aarch64 with fixtures of the selected guest.

#### Scenario: Default test command
- **WHEN** the default workspace tests run on a host without macOS or a Mac
- **THEN** lifecycle cases run against the hardware-free test backend and no VZ guest case runs

#### Scenario: VZ guest tier
- **WHEN** the guest tier is run with `NESTLET_TEST_BACKEND=vz` on Apple Silicon with the helper and the fixtures of the selected guest
- **THEN** results name the backend, guest, host, macOS version and fixtures and make no claim for any other backend or guest
