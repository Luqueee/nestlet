## MODIFIED Requirements

### Requirement: Detached ownership
A machine created or forked with detached ownership SHALL live until it is deleted or until its host stops without being able to keep it, with no owner stream, grace period or lease. A fork SHALL have the ownership its own request asks for, whatever the ownership of its source. A machine forked with `nestlet fork` SHALL be detached.

#### Scenario: Detached machine outlives its creator
- **WHEN** a client creates a detached machine and then closes its connection or exits
- **THEN** the machine keeps running, other clients can list it, run processes in it, stop, restart and delete it, and the host never reclaims it on a timer

#### Scenario: Fork from the command line
- **WHEN** a user runs `nestlet fork web --name copy` and the command ends
- **THEN** `copy` keeps running past the grace period of the host, until it is removed or the host stops

#### Scenario: Detached machine refuses owner and lease calls
- **WHEN** a caller opens an owner stream for a detached machine or renews its lease
- **THEN** the host refuses with FAILED_PRECONDITION and the machine's lifetime does not change

#### Scenario: Detached machine and host shutdown
- **WHEN** the host stops while a detached machine that cannot be kept is running
- **THEN** the machine is ended as any other machine of that host and is not listed by the next host session
