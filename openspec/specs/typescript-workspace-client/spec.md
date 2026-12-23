# typescript-workspace-client Specification

## Purpose

Let TypeScript consumers create and manage local Nestlet workspace leases without invoking a CLI or implementing the host protocol.

## Requirements

### Requirement: Backend-specific host requirements
An embedded local runtime SHALL require Linux x86-64, usable `/dev/kvm`, and version-matched SDK artifacts. Otherwise it SHALL fail with an actionable error without starting a VM or falling back to an installed host. Explicit external hosts retain their existing platform and connection requirements.

#### Scenario: Backend does not fit the host
- **WHEN** embedded execution is requested on an unsupported platform or without usable `/dev/kvm`
- **THEN** the client reports the missing prerequisite and does not connect to a system daemon

#### Scenario: Backend fits the host
- **WHEN** a supported application starts a machine with all embedded artifacts and no system Nestlet installation
- **THEN** the runtime starts it without requiring `nestlet daemon install`

### Requirement: Typed machine construction
`nestlet` SHALL export Machine, Image, SystemDisk, Network, Volume and Snapshot. Imports and builders SHALL perform no I/O. `Machine.start(image)` and `Machine.builder(name).image(image).start()` SHALL share defaults and validation for local tags and Image handles. Builders SHALL support cpus, memory, disk, network and mount. Start SHALL wait for guest control and configuration, not application readiness, without implicit pulls or image command execution.

#### Scenario: Equivalent minimal starts
- **WHEN** a caller uses either form for the same local image with no overrides
- **THEN** each gets a distinct controlled machine with the same resource defaults, no external NIC and the same pinned image digest

#### Scenario: Invalid plan
- **WHEN** a plan lacks both an image and a system disk, requests zero CPUs or supplies an invalid byte size
- **THEN** start fails before allocating a machine and identifies the offending field

### Requirement: Resource references and optional machine names
`Machine.start` and `.image` SHALL accept an Image or local tag/digest, `.system` a SystemDisk or generation ID, `.mount` a Volume or name/ID, `Machine.restore` a Snapshot or name/ID and `Machine.fork` a Machine or name/ID. Machine names SHALL be optional for builders, starts, forks and restores. Every new machine SHALL receive a unique ID regardless of name.

#### Scenario: Equivalent forms
- **WHEN** a caller uses a handle and then its corresponding identifier in each resource position
- **THEN** both select the same resource generation if unchanged, with the same authorization and validation

#### Scenario: Anonymous machines
- **WHEN** a caller starts two machines with `Machine.builder().image(image).start()` and forks one without options
- **THEN** all three are independently addressable by ID without supplying a name

#### Scenario: Wrong kind
- **WHEN** a caller supplies an Image object to fork or a Machine to restore
- **THEN** TypeScript rejects the call and untyped callers receive an invalid-reference error before allocation

### Requirement: Distinct system disk source
The builder SHALL accept exactly one of `image`, `system` and `snapshot`, the last a disk Snapshot or its name. System machines SHALL support `seal` rather than `commit`. Successful seal SHALL leave the source stopped with a new private overlay required for any subsequent start. The SDK SHALL reject using an OCI handle as a boot disk or a disk generation as a memory checkpoint.

#### Scenario: Cold start from a sealed disk
- **WHEN** a caller uses `Machine.builder(name).system(await SystemDisk.open(id)).start()`
- **THEN** it starts a new server without restoring RAM or requiring an OCI tag

#### Scenario: Cold start from a snapshot
- **WHEN** a caller uses `Machine.builder(name).snapshot('ready').start()` or `Machine.start({ snapshot: 'ready' })`
- **THEN** each starts a new machine from that disk snapshot with the same defaults and validation

#### Scenario: Two sources
- **WHEN** a plan names a snapshot together with an image or a system disk
- **THEN** start fails before allocating a machine and identifies the conflicting fields

### Requirement: Commands and workspace files
A running machine SHALL expose `exec(argv)` for literal arguments and `exec(string)` for explicit guest shell execution, returning status, stdout and stderr separately. It SHALL distinguish nonzero exit from transport loss and bound time and output with observable limits. `files.read`, `files.write` and `files.upload` SHALL operate within the guest workspace, preserve binary contents and reject path escapes including symlink traversal. Only upload reads a caller-selected local source.

#### Scenario: Literal argument and exit status
- **WHEN** an argv command receives a shell metacharacter and exits 7 after writing both streams
- **THEN** the argument is not evaluated and the caller receives both streams and status 7

#### Scenario: File round trip
- **WHEN** the caller uploads or writes binary data and reads the destination
- **THEN** the bytes match and an attempted write through an escaping link fails without modifying its target

### Requirement: Owned machine lifecycle
A Machine SHALL expose its ID, state, `stop`, `start`, `restart`, `destroy` and async disposal. Stop SHALL retain the writable disk under its ownership, restart SHALL preserve disk changes but not RAM, and destroy or async disposal SHALL release ephemeral resources without deleting explicitly durable resources. External-host machines SHALL continue to use their existing lease semantics; embedded machines SHALL be owned by their runtime and SHALL surface incomplete cleanup.

#### Scenario: Restart and dispose
- **WHEN** a caller writes a file, restarts the machine and exits an `await using` scope exceptionally
- **THEN** the file survives restart and disposal attempts confirmed destruction even on that exceptional exit

#### Scenario: Terminal handle
- **WHEN** a caller destroys an already destroyed machine and then requests execution
- **THEN** destruction is idempotent and execution reports a terminal handle rather than starting another machine

### Requirement: Managed local machine client
The library SHALL provide `createNestletClient`, whose `machines` expose the existing typed machine operations. With no external host explicitly selected, operations SHALL execute through a lazily created embedded runtime owned by the client. A `socketPath` SHALL continue to select the named external host. Import and client creation SHALL perform no infrastructure acquisition.

#### Scenario: Use a private host
- **WHEN** a caller starts two machines through one default client
- **THEN** they have distinct IDs, share its embedded runtime and can be destroyed independently

#### Scenario: Use a borrowed host
- **WHEN** a client explicitly connected to an existing host closes
- **THEN** it releases only resources it owns and does not stop that host

#### Scenario: Unused client
- **WHEN** a client is created and closed without a machine call
- **THEN** no runtime is initialized, host contacted or process launched

### Requirement: Zero-argument client resolution
`createNestletClient()` SHALL use its version-matched in-process embedded runtime, not an available shared socket or a host executable. An explicitly supplied `socketPath` SHALL select that external host. Existing environment-based explicit selection used by the high-level facade SHALL remain explicit; neither route SHALL silently fall back to the other. The client SHALL NOT download engine artifacts at first use.

#### Scenario: Shared daemon present
- **WHEN** the standard socket answers and the caller uses a default client
- **THEN** the client uses its own embedded runtime and leaves the daemon untouched

#### Scenario: Not installed
- **WHEN** an embedded artifact is missing or incompatible
- **THEN** the first machine operation returns an actionable error and does not start or connect to a host

#### Scenario: No daemon, installed host
- **WHEN** no daemon answers but a host executable is installed on PATH
- **THEN** the default client uses the embedded runtime rather than the installed executable

#### Scenario: Explicit socket
- **WHEN** the caller supplies `socketPath`
- **THEN** the client connects to that socket without starting the embedded runtime

#### Scenario: Removed host option
- **WHEN** a caller passes the former `host` executable and assets option
- **THEN** it is rejected and the caller is directed to explicit host selection or the embedded default

### Requirement: No host or CLI configuration in the library
The library SHALL NOT offer a `host` option naming executable, assets, backend, images or system, and SHALL NOT read the CLI's or the host's configuration files.

#### Scenario: No configuration read
- **WHEN** a host config file or a CLI config file exists beside the caller's process
- **THEN** the library does not open it

### Requirement: Image names pull on start
`builder().image(reference)` SHALL accept a Docker-style short name and rely on the host to pull it when missing; the SDK SHALL NOT pull or resolve images itself.

#### Scenario: Short name builder
- **WHEN** a caller builds a machine with `image('alpine')` on a host that lacks it
- **THEN** the host pulls it and the machine starts
