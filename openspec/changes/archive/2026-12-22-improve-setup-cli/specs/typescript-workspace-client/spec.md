# Spec Delta

## MODIFIED Requirements

### Requirement: Backend-specific host requirements
A private host launch SHALL require Linux x64 and an accessible `/dev/kvm` for the default `qemu` backend, and installed guest assets for the host's version. Otherwise it SHALL fail before starting any process and name the missing requirement, naming `nestlet daemon install` when the cause is a missing install. The SDK SHALL NOT select a backend or accept asset paths; a host on another platform is reached only through `socketPath`.

#### Scenario: Backend does not fit the host
- **WHEN** a private launch is requested on a non-Linux or non-x64 host, or on a host without an accessible `/dev/kvm`
- **THEN** the client fails before starting any process and names the missing requirement

#### Scenario: Backend fits the host
- **WHEN** a private launch is requested on Linux x64 with `/dev/kvm`, `nestletd` on `PATH` and installed assets
- **THEN** the client launches the host with its defaults and writes no host configuration


### Requirement: Zero-argument client resolution
`createNestletClient()` SHALL resolve its host on the first machine call, in this order: an explicit `socketPath`; the standard shared socket if a connection succeeds; a private host from `nestletd` on `PATH`; a private host from the engine in `@nestlet/engine-linux-x64`. If none is available, or `/dev/kvm` is unusable, it SHALL fail with a typed error naming `nestlet daemon install`, and SHALL NOT download anything.

#### Scenario: Shared daemon present
- **WHEN** the standard socket answers
- **THEN** the client uses it and launches no process

#### Scenario: No daemon, installed host
- **WHEN** nothing answers on the standard socket and `nestletd` and its assets are installed
- **THEN** the client launches a private host and uses it

#### Scenario: Not installed
- **WHEN** nothing answers on the standard socket, `nestletd` is not on `PATH` and the engine package is not installed
- **THEN** the first machine call fails with a typed error naming `nestlet daemon install` and nothing is started

#### Scenario: Removed host option
- **WHEN** a caller passes the former `host` option with executable and assets
- **THEN** the type check fails and, at run time, the library rejects it naming `socketPath` and `nestlet daemon install`

