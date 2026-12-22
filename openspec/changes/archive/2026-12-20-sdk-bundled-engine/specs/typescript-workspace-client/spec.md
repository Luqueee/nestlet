## MODIFIED Requirements

### Requirement: Zero-argument client resolution
`createNestletClient()` SHALL resolve its host on the first machine call, in this order: an explicit `socketPath`; the standard shared socket if a connection succeeds; a private host from `nestlet-host` on `PATH`; a private host from the engine in `@nestlet/engine-linux-x64`. If none is available, or `/dev/kvm` is unusable, it SHALL fail with a typed error naming `nestlet setup`, and SHALL NOT download anything.

#### Scenario: Shared daemon present
- **WHEN** the standard socket answers
- **THEN** the client uses it and launches no process

#### Scenario: No daemon, installed host
- **WHEN** nothing answers on the standard socket and `nestlet-host` and its assets are installed
- **THEN** the client launches a private host and uses it

#### Scenario: Not installed
- **WHEN** nothing answers on the standard socket, `nestlet-host` is not on `PATH` and the engine package is not installed
- **THEN** the first machine call fails with a typed error naming `nestlet setup` and nothing is started

#### Scenario: Removed host option
- **WHEN** a caller passes the former `host` option with executable and assets
- **THEN** the type check fails and, at run time, the library rejects it naming `socketPath` and `nestlet setup`
