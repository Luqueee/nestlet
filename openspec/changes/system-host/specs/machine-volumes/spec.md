## MODIFIED Requirements

### Requirement: Volume creation
The system SHALL provide `Volume.create(name, size)` which creates an empty, durable volume on the connected host and returns a host-scoped handle. The name SHALL be unique among the caller's volumes on that host and the size SHALL be a positive byte count within host policy limits. The system SHALL reject a duplicate name, an invalid name or an out-of-policy size without creating anything.

#### Scenario: Create a volume
- **WHEN** a caller invokes `Volume.create("data", size)` with an unused name and a permitted size
- **THEN** the host creates an empty volume and returns a handle that reports its name and size

#### Scenario: Duplicate name
- **WHEN** a caller creates a volume whose name already exists on the same host
- **THEN** the call fails with a distinguishable already-exists error and the existing volume is unchanged

#### Scenario: Size above host policy
- **WHEN** the requested size exceeds the host limit or available quota
- **THEN** the call fails with a distinguishable quota error and no storage remains allocated
