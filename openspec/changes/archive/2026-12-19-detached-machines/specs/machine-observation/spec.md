## MODIFIED Requirements

### Requirement: Observe a machine without owning it
An SDK SHALL let a client open a machine by id for reading its state without starting an owner stream. An observer SHALL NOT keep the machine alive, change it or destroy it, and closing it SHALL NOT change the machine's lifetime. An observer MAY run a process in the machine, as the CLI's `exec` does; that process neither keeps the machine alive nor changes its lifetime.

#### Scenario: Observe a running machine
- **WHEN** a client opens a running machine by id
- **THEN** the observer reports the machine's id and state
- **AND** the machine's owner is unchanged

#### Scenario: Unknown machine
- **WHEN** a client opens an id that no machine has
- **THEN** the call fails with `not_found`

