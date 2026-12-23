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

### Requirement: Volume files without a row are kept
The host SHALL NOT delete a volume image that has no row, since it may hold user data. It SHALL log the file. Temporary creation files of dead creators MAY be deleted.

#### Scenario: Orphan image
- **WHEN** a store holds `old.img` with no row
- **THEN** the host leaves it in place and logs it

### Requirement: Machine registry
The database SHALL register every machine the host can keep: ID, name, image reference and digest, state, whether its last stop was clean, owner and creation time, and the complete request that created it. A name SHALL be unique among the registered machines of one owner; two owners MAY use the same name. The disks of a registered machine SHALL live under `<store>/machines/`, and a registered machine SHALL exist if and only if its row is `kept`.

#### Scenario: Name taken by another host
- **WHEN** a host creates a detached machine whose name a kept machine of another host on the same store already has
- **THEN** the creation fails as already existing and nothing is created

#### Scenario: Same name, two owners
- **WHEN** two users of a system host each create a detached machine named `dev`
- **THEN** both exist and each user's name resolves to that user's machine only

#### Scenario: Definition survives
- **WHEN** a kept machine is adopted by a later host
- **THEN** it reports the image, resources, network and environment of the request that created it

### Requirement: Machine ownership
A host SHALL own a registered machine only while it holds an exclusive lock on the machine's directory, so that a machine is never started by two hosts. A host SHALL NOT adopt, modify or remove a machine whose lock another live process holds.

#### Scenario: Two hosts, one store
- **WHEN** a host starts while another live host owns a kept machine of the same store
- **THEN** the new host neither lists nor modifies that machine

### Requirement: Crash-safe machine creation and removal
Creation and removal of a registered machine SHALL be two-phase, with the intermediate state in the database. A creation or removal whose host died SHALL be finished by the next host that adopts the store's machines. A machine whose host died while it ran SHALL be removed, and one that was stopped SHALL be kept.

#### Scenario: Host killed while creating
- **WHEN** a host is killed after inserting a machine row and before the machine is ready
- **THEN** the next host removes the partial directory and the row, and the name can be used again

#### Scenario: Host killed while removing
- **WHEN** a host is killed after marking a machine as removing
- **THEN** the next host finishes the removal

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
