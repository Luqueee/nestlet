## ADDED Requirements

### Requirement: Short machine IDs
The host SHALL assign each new machine a random 12-character lowercase hexadecimal ID that no machine in its registry holds. Clients SHALL treat IDs as opaque strings. Machines kept from an earlier version SHALL keep their existing ID.

#### Scenario: Create a machine
- **WHEN** a caller creates a machine
- **THEN** its ID has 12 lowercase hexadecimal characters and every machine operation accepts it

#### Scenario: Repeated ID
- **WHEN** the generated ID already belongs to a registered machine
- **THEN** the creation fails and the registered machine is unchanged
