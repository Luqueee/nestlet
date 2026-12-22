## MODIFIED Requirements

### Requirement: Volume registry in the database
The database SHALL store each directory volume's name, identity, host path, owner, state and creation time. A volume SHALL exist if and only if its row is ready. Name uniqueness per owner SHALL be enforced transactionally; directory contents SHALL NOT count as allocated image-volume quota.

#### Scenario: Same name from two hosts
- **WHEN** two hosts sharing a store concurrently register the same name for the same owner
- **THEN** one succeeds and the other reports already-exists

#### Scenario: Same name, two owners
- **WHEN** two users of a system host each create a volume named `data`
- **THEN** both volumes exist and each name opens its owner's volume only

#### Scenario: Quota at the limit
- **WHEN** a caller registers a directory whose contents exceed the former image-volume quota
- **THEN** the former image-volume quota does not reject the registration

### Requirement: Crash-safe creation and removal
Creation and removal of directory registrations SHALL be crash-safe and MUST NOT delete or alter registered directories after successful creation. Recovery SHALL remove incomplete registrations and finish incomplete removals without affecting another live operation. Recovery MAY remove an empty managed directory created by an unfinished operation; it SHALL preserve caller-supplied directories.

#### Scenario: Host killed while creating
- **WHEN** a host dies before a directory registration is ready
- **THEN** recovery removes the incomplete registration, preserves any caller-supplied directory and permits the name to be reused

#### Scenario: Host killed while removing
- **WHEN** a host dies during removal of a registration
- **THEN** recovery finishes unregistering it and preserves the directory and contents
