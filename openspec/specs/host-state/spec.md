# host-state Specification

## Purpose

Define where the host keeps durable metadata: one transactional SQLite database per store, shared by every host process that uses the store, with versioned migrations and crash-safe creation and removal of what it registers. Heavy data stays in files; the database says what exists and who owns it.

## Requirements

### Requirement: One database per store
The host SHALL keep its durable metadata in one SQLite database at `<store>/nestlet.db` with mode `0600`, shared by every host process that uses the store. Writes SHALL be durable before the host reports success. Heavy data (disks, images, volume contents) SHALL stay in files.

#### Scenario: New store
- **WHEN** a host opens a store that has no database
- **THEN** it creates `nestlet.db` with mode `0600` at the current schema version

#### Scenario: Two hosts, one store
- **WHEN** two host processes use the same store at once
- **THEN** both see the same metadata and neither corrupts it

### Requirement: Versioned migrations
The schema version SHALL be stored in the database and migrations SHALL only go forward, each in one transaction. A host SHALL refuse to open a database whose version is newer than it knows, without modifying it.

#### Scenario: Older database
- **WHEN** a host opens a database at an older version
- **THEN** it migrates it and starts

#### Scenario: Newer database
- **WHEN** a host opens a database at a newer version
- **THEN** it exits with an error naming the file and both versions, and leaves the database unchanged

### Requirement: Damaged database stops the host
The host SHALL NOT start when the database cannot be read, and SHALL NOT replace or recreate it. The error SHALL name the file.

#### Scenario: Unreadable file
- **WHEN** `nestlet.db` is not a valid database
- **THEN** the host exits with an error naming the file and the file is unchanged

### Requirement: Volume registry in the database
The registry of volumes SHALL be rows in the database: name, ID, size, state, owner and creation time. A volume SHALL exist if and only if its row is `ready`. Name uniqueness and the host's total quota SHALL be enforced in the transaction that inserts the row.

#### Scenario: Same name from two hosts
- **WHEN** two hosts create the same volume name at once
- **THEN** one creation succeeds and the other fails as already existing

#### Scenario: Quota at the limit
- **WHEN** two hosts create volumes whose sizes together exceed the quota
- **THEN** the sum of the volumes that exist never exceeds the quota

### Requirement: Crash-safe creation and removal
Creation and removal of a volume SHALL be two-phase, with the intermediate state in the database. A creation or removal whose process died SHALL be finished by the next host that opens the store: an unfinished creation is deleted, an unfinished removal is completed. A live creator SHALL NOT be disturbed.

#### Scenario: Host killed while creating
- **WHEN** a host is killed after inserting the row and before the volume is ready
- **THEN** the next host removes the partial file and the row, and the name can be created again

#### Scenario: Host killed while removing
- **WHEN** a host is killed after marking a volume as removing
- **THEN** the next host finishes the removal

### Requirement: Volume files without a row are kept
The host SHALL NOT delete a volume image that has no row, since it may hold user data. It SHALL log the file. Temporary creation files of dead creators MAY be deleted.

#### Scenario: Orphan image
- **WHEN** a store holds `old.img` with no row
- **THEN** the host leaves it in place and logs it
