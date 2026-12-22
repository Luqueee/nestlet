## MODIFIED Requirements

### Requirement: The standard socket
The CLI's standard socket SHALL be `/run/nestlet/host.sock` when a host answers there and otherwise `$XDG_RUNTIME_DIR/nestlet/host.sock`.

#### Scenario: Only a user host
- **WHEN** nothing answers on the system socket and a user host answers on the user socket
- **THEN** the CLI uses the user host

### Requirement: Clients try the system host first
The CLI SHALL try `/run/nestlet/host.sock` before the user socket. It SHALL use the system socket only when it and its directory are owned by root and cannot be changed by others, and otherwise SHALL refuse it and say why. The SDKs SHALL NOT discover a host: they run an embedded runtime unless the application names a socket (see `sdk-embedded-runtime`).

#### Scenario: System host answers
- **WHEN** a system host answers and a user host also exists
- **THEN** the CLI uses the system host and starts no process

#### Scenario: Planted socket
- **WHEN** the system socket is owned by a user other than root
- **THEN** the CLI does not connect to it and says why

#### Scenario: Private host
- **WHEN** an application starts a default SDK client while a system host answers
- **THEN** the client runs its own embedded runtime and does not contact the system host
