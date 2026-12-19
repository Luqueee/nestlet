## MODIFIED Requirements

### Requirement: Backend-specific host requirements
A private host launch SHALL require Linux x64 and an accessible `/dev/kvm` for the default `qemu` backend, and installed guest assets for the host's version. Otherwise it SHALL fail before starting any process and name the missing requirement, naming `nestlet setup` when the cause is a missing install. The SDK SHALL NOT select a backend or accept asset paths; a host on another platform is reached only through `socketPath`.

#### Scenario: Backend does not fit the host
- **WHEN** a private launch is requested on a non-Linux or non-x64 host, or on a host without an accessible `/dev/kvm`
- **THEN** the client fails before starting any process and names the missing requirement

#### Scenario: Backend fits the host
- **WHEN** a private launch is requested on Linux x64 with `/dev/kvm`, `nestlet-host` on `PATH` and installed assets
- **THEN** the client launches the host with its defaults and writes no host configuration

### Requirement: Managed local machine client
The library SHALL provide `createNestletClient`, whose `machines` give typed machine operations over the compatible Unix-socket host API. Called with no arguments it SHALL use the standard shared socket when a host answers there (a borrowed host) and otherwise lazily launch a private owned host with the same defaults and owner-only socket permissions. A `socketPath` SHALL be used as is. Import and client creation SHALL perform no infrastructure acquisition.

#### Scenario: Use a private host
- **WHEN** a caller starts two machines through one private client
- **THEN** they have distinct IDs, share the host, and can be destroyed independently

#### Scenario: Use a borrowed host
- **WHEN** a client connected to an existing host closes
- **THEN** it destroys only the machines it owns and does not stop that host

#### Scenario: Unused client
- **WHEN** a client is created and closed without a machine call
- **THEN** no host is contacted or launched

## ADDED Requirements

### Requirement: Zero-argument client resolution
`createNestletClient()` SHALL resolve its host on the first machine call, in this order: an explicit `socketPath`; the standard shared socket if a connection succeeds (including one answered by socket activation); a private host launched from `nestlet-host` on `PATH`. If the executable, the installed assets or `/dev/kvm` is missing, it SHALL fail with a typed error whose message names `nestlet setup`; it SHALL NOT download anything or connect to any other host.

#### Scenario: Shared daemon present
- **WHEN** the standard socket answers
- **THEN** the client uses it and launches no process

#### Scenario: No daemon, installed host
- **WHEN** nothing answers on the standard socket and `nestlet-host` and its assets are installed
- **THEN** the client launches a private host and uses it

#### Scenario: Not installed
- **WHEN** nothing answers on the standard socket and `nestlet-host` is not on `PATH`
- **THEN** the first machine call fails with a typed error naming `nestlet setup` and nothing is started

#### Scenario: Removed host option
- **WHEN** a caller passes the former `host` option with executable and assets
- **THEN** the type check fails and, at run time, the library rejects it naming `socketPath` and `nestlet setup`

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
