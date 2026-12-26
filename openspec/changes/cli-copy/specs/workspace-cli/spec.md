## ADDED Requirements

### Requirement: Copy files with a machine
The CLI SHALL provide `nestlet cp [--exclude NAME]... SOURCE DEST`. Exactly one of SOURCE and DEST SHALL be `MACHINE:PATH`, where MACHINE is an ID or a live name and PATH is absolute. A Windows drive letter SHALL be read as a local path. The other side is a local path.

#### Scenario: Two local or two machine paths
- **WHEN** neither side, or both sides, are `MACHINE:PATH`
- **THEN** the CLI exits nonzero without connecting


### Requirement: What a copy writes
`nestlet cp` SHALL copy a regular file or a directory with its contents, keeping file modes where the receiving system has them, copying symbolic links without following them, overwriting existing files and leaving other files. A failed copy SHALL exit nonzero and MAY leave part of the files.

#### Scenario: Destination is a directory or a new name
- **WHEN** DEST is an existing directory
- **THEN** the copy goes inside it under the source name; otherwise the copy takes the DEST name and missing parents are created

#### Scenario: Contents of a directory
- **WHEN** SOURCE is `.` or ends in `/.`
- **THEN** the contents of that directory are copied into DEST

#### Scenario: Exclude
- **WHEN** `--exclude NAME` is given
- **THEN** every file or directory with that exact name is skipped at any depth

#### Scenario: Copy a project in
- **WHEN** a user runs `nestlet cp --exclude node_modules . t:/app` and `/app` does not exist
- **THEN** `/app` holds the contents of the current directory without any `node_modules`

#### Scenario: Copy results out
- **WHEN** a user runs `nestlet cp t:/app/coverage .`
- **THEN** `./coverage` holds the files of `/app/coverage` from the machine

#### Scenario: Large file
- **WHEN** a user copies a file of 200 MiB in and out again
- **THEN** both copies complete and the bytes are the same

#### Scenario: Entry that leaves the destination
- **WHEN** a machine sends an entry that would be written outside the local DEST, by its name or through a symbolic link
- **THEN** the CLI writes nothing outside DEST and exits nonzero

#### Scenario: Missing source
- **WHEN** SOURCE does not exist on either side
- **THEN** the CLI exits nonzero, names the path and creates nothing

#### Scenario: Stopped machine or no tar
- **WHEN** the machine is not running, or its image has no `sh` or `tar`
- **THEN** the CLI exits nonzero with a message that says which
