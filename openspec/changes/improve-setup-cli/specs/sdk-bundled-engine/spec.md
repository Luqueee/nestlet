# Spec Delta

## MODIFIED Requirements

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

