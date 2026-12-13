# macos-guest Specification

## Purpose

Define the macOS aarch64 guest on the VZ backend: the sealed bundle it boots from, the identity and disks each workspace instance gets, how the control channel and the Darwin agent work, which capabilities are declared, the concurrent-guest limit and the evidence that may be claimed.

## ADDED Requirements

### Requirement: Sealed bundle integrity
A macOS guest SHALL boot only from a bundle whose manifest lists the SHA-256 digest of every bundle file (installed disk, auxiliary storage, hardware model) and whose files all match it. Before creating any instance resource the host SHALL verify the manifest and every digest and SHALL reject a missing file, an unlisted file, a mismatch or an unsupported manifest version, naming the file. The host SHALL NOT modify the bundle.

#### Scenario: Valid bundle
- **WHEN** a workspace starts from a bundle whose files match its manifest
- **THEN** start proceeds to preparation and the bundle's bytes are unchanged afterwards

#### Scenario: Damaged or incomplete bundle
- **WHEN** a bundle file is missing, extra, or differs from its recorded digest
- **THEN** start fails naming the file and no instance directory, disk or socket exists afterwards

### Requirement: Per-instance machine
Each macOS workspace instance SHALL run on its own copy-on-write clone of the bundle disk and of the auxiliary storage, made with the file system's clone call and failing, never copying fully, when cloning is not possible. Each instance SHALL have a machine identifier of its own, so two instances of one bundle are distinct machines. Writes in one instance SHALL NOT be visible in another instance or in the bundle.

#### Scenario: Two instances of one bundle
- **WHEN** two instances are prepared from one bundle and one writes to its disk
- **THEN** the other instance and the bundle are unchanged and the two have different machine identifiers

#### Scenario: Clone not supported
- **WHEN** the bundle and the instance directory cannot share a clone
- **THEN** preparation fails with the clone call's error and creates no disk

### Requirement: Headless boot
The macOS guest SHALL boot from the bundle with the framework's macOS boot loader, the machine's vCPU count and memory, the cloned disk and auxiliary storage, and an entropy device. Starting SHALL NOT require a window on the host. The framework's refusal to start or validate the machine SHALL fail start with its reason as backend diagnostics.

#### Scenario: Boot to control readiness
- **WHEN** a workspace starts from a valid bundle on Apple Silicon
- **THEN** the guest boots without any host window and reaches control readiness within the start timeout

#### Scenario: Framework refuses the machine
- **WHEN** the framework rejects the configuration, for example an unsupported hardware model
- **THEN** the helper exits non-zero with the framework's reason and start fails with it as diagnostics

### Requirement: Control channel over a virtio socket
The control channel of a macOS guest SHALL be a virtio socket stream that the guest agent opens to a fixed host port and that the helper passes unchanged, in both directions, to the runtime-owned control socket. Readiness bytes and the control protocol SHALL be identical to those used with QEMU and with VZ Linux guests. The agent SHALL NOT depend on the host being connected when it starts.

#### Scenario: Readiness through the socket
- **WHEN** the agent connects and writes its readiness bytes
- **THEN** the runtime reads them from its control socket exactly as with other backends and negotiates control normally

#### Scenario: Agent starts before the host listens
- **WHEN** the agent starts while the host side is not yet accepting
- **THEN** the agent retries until it connects or the start timeout elapses and readiness is unaffected by the order

#### Scenario: No agent
- **WHEN** the guest never connects
- **THEN** start fails at the start timeout with the guest's absence reported and cleanup attempted

### Requirement: Darwin agent declares only what it implements
The Darwin agent SHALL negotiate the platform macOS aarch64 and SHALL advertise only capabilities it implements. In this phase it SHALL support starting guest-root processes, waiting for them, and delivering their output and exit status, and SHALL NOT advertise workspace root, workspace proxy environment, foreground I/O, guest statistics or workspace DNS. The agent SHALL be started at guest boot by the guest's service manager without any logged-in user.

#### Scenario: Guest-root command
- **WHEN** the runtime starts `/usr/bin/uname -sm` with the guest root
- **THEN** the output is `Darwin arm64` and the exit status is 0

#### Scenario: Unadvertised operation
- **WHEN** a workspace-root command, foreground attach or workspace DNS is requested
- **THEN** the runtime fails the request before issuing it, naming the missing capability

#### Scenario: Boot without login
- **WHEN** an instance boots from a sealed bundle with nobody logged in
- **THEN** the agent still reaches control readiness

### Requirement: Declared capabilities are truthful for macOS
The macOS guest SHALL declare platform macOS aarch64, no console device, no user-mode network, no host forwarding, no OCI workspace and no workspace or input disk. A request for any of these SHALL fail before any instance resource is created, naming the backend, the guest and the missing capability.

#### Scenario: Image or network requested
- **WHEN** a workspace on a macOS guest requests an OCI image, a workspace disk, networking or host forwards
- **THEN** start fails naming the missing capability and no instance directory exists afterwards

#### Scenario: Conformance skips
- **WHEN** the conformance suite runs against the macOS guest
- **THEN** cases that need an undeclared capability are reported as skipped with that capability, and no case is silently omitted

### Requirement: Concurrent macOS guest limit
The system SHALL NOT claim more concurrent macOS guests on one host than the framework allows, SHALL NOT work around the limit, and SHALL report a start the framework refuses with the framework's reason as backend diagnostics, leaving nothing behind.

#### Scenario: Start beyond the limit
- **WHEN** the framework refuses to start another macOS guest because too many are running
- **THEN** start fails with that reason, owned resources are removed and the running guests are unaffected

### Requirement: Bundle preparation is out of band
The runtime SHALL NOT download restore images, install macOS, create bundles or accept any license terms on the user's behalf. The documentation SHALL describe how to produce a bundle (restore-image install, one interactive first-boot pass, agent installation, sealing) and who supplies each input.

#### Scenario: Documentation review
- **WHEN** the bundle documentation is read
- **THEN** every step names the tool or the manual action, the inputs the user supplies and the checks that confirm the result

### Requirement: macOS guest evidence is bounded
Documentation and declarations SHALL NOT claim for the macOS guest networking, state save or restore, a minimum macOS version, performance, concurrency beyond what was run, or any security or licensing property. They SHALL list which scenarios were run on which host and guest macOS versions and hardware, and state that everything else is untested.

#### Scenario: Documentation review
- **WHEN** the macOS guest documentation is read
- **THEN** it lists the scenarios run with host and guest versions and hardware and states that everything else is untested

#### Scenario: Conformance tier
- **WHEN** the guest tier runs with `NESTLET_TEST_BACKEND=vz` selecting the macOS guest and a bundle on Apple Silicon
- **THEN** results name the backend, guest OS, host and guest macOS versions and bundle digest, and make no claim for any other configuration
