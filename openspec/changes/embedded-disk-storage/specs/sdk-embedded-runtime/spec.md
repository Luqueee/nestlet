## MODIFIED Requirements

### Requirement: Ephemeral state by default
Embedded execution SHALL keep its state only for the lifetime of its runtime, with no named runtime files or persistent store remaining. By default, image data, disks and snapshots SHALL use unnamed disk-backed files, and other runtime state SHALL stay in memory. It SHALL NOT use a persistent cache. This is not a secure-erasure guarantee: freed disk blocks, OS swap, core dumps, system logs, SDK artifacts and user-selected destinations are outside its scope.

#### Scenario: No persistent runtime state
- **WHEN** an application runs and closes an embedded machine using its defaults
- **THEN** no Nestlet runtime store, image cache, disk, snapshot, socket or temporary runtime file remains on the host
- **AND** no preexisting Nestlet store or external host is modified

#### Scenario: Insufficient volatile storage
- **WHEN** the runtime's storage cannot be allocated or reaches its limit during preparation or execution
- **THEN** the operation reports the failure and cleans up its owned partial resources without switching storage mode

#### Scenario: Explicit user data
- **WHEN** a caller explicitly mounts or exports data to a user-selected destination
- **THEN** the operation uses that destination and closing the runtime does not delete the user's data

#### Scenario: Disk space is released after abrupt termination
- **WHEN** the application is killed while a machine is running with default storage
- **THEN** the space used by its images, disks and snapshots is freed without a later cleanup step

#### Scenario: The filesystem runs out of space
- **WHEN** a guest write fails because the storage filesystem is full
- **THEN** the runtime reports the failure instead of leaving the machine paused without explanation

## ADDED Requirements

### Requirement: Explicit in-memory storage
TypeScript and Go embedded clients SHALL offer an explicit in-memory storage mode, fixed for the runtime's lifetime, in which the runtime writes none of its state to disk-backed files. The mode SHALL NOT change machine, image or snapshot semantics. Selecting a storage mode together with an explicit external host SHALL be rejected.

#### Scenario: Run in memory
- **WHEN** a client selects in-memory storage and starts a machine from an image
- **THEN** layers, disks and snapshots stay in memory and no disk-backed runtime file is created

#### Scenario: Disk storage is unavailable
- **WHEN** default storage is selected and the temporary directory is missing, read-only, memory-backed or lacks unnamed files
- **THEN** the first operation fails, names the cause and the in-memory option, and does not switch mode

#### Scenario: External host
- **WHEN** a client selects both an external host and a storage mode
- **THEN** the client rejects the configuration without contacting the host
