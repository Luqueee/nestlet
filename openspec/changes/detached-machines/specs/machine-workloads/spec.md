## ADDED Requirements

### Requirement: Detached ownership
A machine created with detached ownership SHALL live until it is deleted or the host stops, with no owner stream, grace period or lease.

#### Scenario: Detached machine outlives its creator
- **WHEN** a client creates a detached machine and then closes its connection or exits
- **THEN** the machine keeps running, other clients can list it, run processes in it, stop, restart and delete it, and the host never reclaims it on a timer

#### Scenario: Detached machine refuses owner and lease calls
- **WHEN** a caller opens an owner stream for a detached machine or renews its lease
- **THEN** the host refuses with FAILED_PRECONDITION and the machine's lifetime does not change

#### Scenario: Detached machine and host shutdown
- **WHEN** the host stops, gracefully or killed, while a detached machine runs
- **THEN** the machine is ended as any other machine of that host and is not listed by the next host session
