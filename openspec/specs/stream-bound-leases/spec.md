# stream-bound-leases Specification

## Purpose

Remove client-side renewal timers: a machine lives while its owner holds a stream, and the host reclaims it when the stream ends.

## Requirements

### Requirement: Lease bound to a stream
A machine SHALL be kept alive by an open owner stream. When the stream ends or goes silent beyond the host's bound, the host SHALL stop and reclaim the machine as it does today for an expired lease. SDKs SHALL need no timer to keep a machine alive.

#### Scenario: Owner disappears
- **WHEN** the process that started a machine exits without cleanup
- **THEN** the host reclaims the machine within the host's lease bound

#### Scenario: Owner reconnects
- **WHEN** a new owner attaches to a running machine by its id
- **THEN** the host accepts the new stream and the previous one no longer keeps the machine alive

### Requirement: Existing guarantees preserved
Reclaiming SHALL still release volumes, TAPs, reservations and disks only after confirmed termination.

#### Scenario: Cleanup order
- **WHEN** a machine is reclaimed
- **THEN** its resources are released after termination is confirmed, and a failed termination keeps them held and reports it
