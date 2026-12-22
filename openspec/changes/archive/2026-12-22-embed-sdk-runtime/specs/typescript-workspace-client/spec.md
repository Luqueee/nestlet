## MODIFIED Requirements

### Requirement: Backend-specific host requirements
An embedded local runtime SHALL require Linux x86-64, usable `/dev/kvm`, and version-matched SDK artifacts. Otherwise it SHALL fail with an actionable error without starting a VM or falling back to an installed host. Explicit external hosts retain their existing platform and connection requirements.

#### Scenario: Backend does not fit the host
- **WHEN** embedded execution is requested on an unsupported platform or without usable `/dev/kvm`
- **THEN** the client reports the missing prerequisite and does not connect to a system daemon

#### Scenario: Backend fits the host
- **WHEN** a supported application starts a machine with all embedded artifacts and no system Nestlet installation
- **THEN** the runtime starts it without requiring `nestlet daemon install`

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
