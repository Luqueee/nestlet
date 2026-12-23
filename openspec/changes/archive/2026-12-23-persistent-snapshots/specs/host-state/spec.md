## ADDED Requirements

### Requirement: Disk snapshot registry
The database SHALL record each disk snapshot's identity, name, owner, creation time, size, source image or disk and default resources. A disk snapshot SHALL exist if and only if its row is ready. Name uniqueness per owner SHALL be enforced transactionally.

#### Scenario: Same name from two processes
- **WHEN** two processes using one store take disk snapshots with the same owner and name concurrently
- **THEN** exactly one succeeds and the other fails with already-exists

#### Scenario: Killed while saving
- **WHEN** a process dies before the row is ready
- **THEN** no snapshot is listed and a later opening removes its files

#### Scenario: Killed while removing
- **WHEN** a process dies during removal
- **THEN** a later opening finishes the removal and machines using that disk are unaffected
