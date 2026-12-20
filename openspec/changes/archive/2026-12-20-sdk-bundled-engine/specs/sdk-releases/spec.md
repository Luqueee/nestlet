## ADDED Requirements

### Requirement: An SDK release requires its engine
An SDK release SHALL refuse to run unless the engine release it pins (the TypeScript optional dependency, the Go digest) is published and its checksum matches the pinned one. `release:prepare sdk` SHALL write the engine version and digest it pins.

#### Scenario: Engine missing
- **WHEN** an SDK release pins an engine version that has no published engine
- **THEN** the run fails before publishing anything

#### Scenario: Digest differs
- **WHEN** the pinned digest differs from the published engine's checksum
- **THEN** the run fails before publishing anything
