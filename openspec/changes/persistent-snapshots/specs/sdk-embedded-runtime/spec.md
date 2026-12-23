## MODIFIED Requirements

### Requirement: Import a system disk into an embedded runtime
Embedded clients SHALL import a caller-selected QCOW2 file, ID and role through a read-only descriptor and return a system-disk reference owned by that runtime. The runtime SHALL validate a temporary copy before publication without modifying the source or accepting external backing files. A usable image contains a bootable system compatible with the Nestlet guest agent.

#### Scenario: Import and use a disk
- **WHEN** a caller imports a valid system disk into an embedded client and starts a system machine from it
- **THEN** the machine supports existing restart, snapshot and fork semantics for the lifetime of that client
- **AND** closing the client releases its imported generation, machines and memory snapshots, while its disk snapshots remain usable without that generation

#### Scenario: Source remains independent
- **WHEN** an import succeeds
- **THEN** the source file is unchanged and later changes to it do not alter the imported generation

#### Scenario: Invalid, duplicate or interrupted import
- **WHEN** the file is invalid, requires an external backing file, the ID already exists, temporary capacity is exhausted or the import is cancelled
- **THEN** the operation fails without publishing a partial generation or modifying the source

#### Scenario: Explicit external host
- **WHEN** a client explicitly connected to an external host requests local system-disk import
- **THEN** it rejects the operation without modifying that host or starting an embedded runtime

### Requirement: Ephemeral state by default
Embedded execution SHALL keep machine disks, forks, imported disks and memory snapshots only for the lifetime of their runtime, in a private directory of that runtime inside the SDK data directory. Only images and disk snapshots SHALL remain, in the SDK data directory. This is not a secure-erasure guarantee: freed disk blocks, OS swap, core dumps, system logs, SDK artifacts and user-selected destinations are outside its scope.

#### Scenario: No persistent runtime state
- **WHEN** an application runs and closes an embedded machine using its defaults
- **THEN** no machine disk, memory snapshot, socket or temporary runtime file remains, and only image data and disk snapshots remain in the SDK data directory
- **AND** no installed host's store is modified

#### Scenario: Insufficient volatile storage
- **WHEN** the data directory cannot be created or written, or its file system fills up during preparation or execution
- **THEN** the operation reports the cause and the location, cleans up its owned partial resources and does not use another location

#### Scenario: Explicit user data
- **WHEN** a caller explicitly mounts or exports data to a user-selected destination
- **THEN** the operation uses that destination and closing the runtime does not delete the user's data

#### Scenario: Guest write finds no space
- **WHEN** a guest write fails because the file system of the data directory is full
- **THEN** the guest receives an I/O error and the machine is not paused, so the caller's command ends instead of waiting

### Requirement: Owned resources and abnormal termination
An embedded runtime SHALL track its machines, processes and temporary artifacts. Normal close SHALL release owned resources or report unconfirmed cleanup. Abrupt application termination SHALL leave no owned QEMU or helper processes, and no named runtime file outside the SDK data directory, without a persistent watchdog or external daemon. Runtime instances SHALL NOT clean up resources in use by each other or by an external host.

#### Scenario: Normal and exceptional disposal
- **WHEN** a client or machine is closed normally or its application scope exits with an exception
- **THEN** all resources it owns are stopped and released, or an actionable cleanup failure is returned

#### Scenario: Process killed during execution
- **WHEN** the application is killed while a machine or helper is running or starting
- **THEN** no owned QEMU or helper remains, and the next runtime that opens the data directory removes its machine disks

#### Scenario: Process killed while writing the data directory
- **WHEN** the application is killed while it stores an image or a disk snapshot
- **THEN** the partial result is never visible, existing data stays valid and a later runtime removes the leftovers

#### Scenario: Independent applications
- **WHEN** two applications use embedded runtimes concurrently and one closes
- **THEN** the other application's machines and any separately running system daemon remain unaffected

## ADDED Requirements

### Requirement: SDK data directory
Embedded runtimes SHALL store images and disk snapshots in `$XDG_STATE_HOME/nestlet/sdk`, with the usual `$HOME` fallback, unless the caller selects a directory. The directory SHALL be private to its owner and shared safely by concurrent runtimes. Selecting one together with an external host SHALL be rejected.

#### Scenario: Image reused by a later run
- **WHEN** an application starts a machine from an image that an earlier run pulled into the same directory
- **THEN** the machine starts without contacting the registry or preparing the image again

#### Scenario: Concurrent programs
- **WHEN** two programs pull and start the same missing image against one directory
- **THEN** both machines start from verified content and neither program corrupts or removes data the other uses

#### Scenario: Selected directory
- **WHEN** a caller selects a data directory
- **THEN** the runtime uses only that directory, and images and snapshots of the default one are not visible

#### Scenario: Unsafe or incompatible directory
- **WHEN** the directory belongs to another user, is accessible to others, is on a recognized network filesystem or was written by a newer SDK
- **THEN** the first operation fails naming the directory and the cause, and leaves it unchanged

#### Scenario: External host
- **WHEN** a client selects both an external host and a data directory or cache limit
- **THEN** the client rejects the configuration without contacting the host

### Requirement: Image cache limit
Embedded runtimes SHALL evict pulled images, least recently used first, while image data exceeds a configurable limit that defaults to 20 GiB. Eviction SHALL NOT remove an image in use by any process, machine or disk snapshot, an image that was built, committed or loaded, or any disk snapshot.

#### Scenario: Limit exceeded
- **WHEN** a pull leaves image data above the limit
- **THEN** unused pulled images are removed by oldest use until it fits or none remains eligible

#### Scenario: Image larger than the limit
- **WHEN** a caller starts a machine from an image larger than the limit
- **THEN** the machine starts and the image becomes eligible for eviction once unused

#### Scenario: Snapshot keeps its base
- **WHEN** the image behind a disk snapshot would be evicted
- **THEN** the data that the snapshot needs is kept and the snapshot still starts
