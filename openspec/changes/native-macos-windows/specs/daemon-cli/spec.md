# Spec Delta

## ADDED Requirements

### Requirement: Only a user host outside Linux
On macOS and Windows `nestlet daemon` SHALL manage only the current user's host, with or without `--user`, and SHALL refuse `--linger`. There the requirements that name systemd, its journal, sudo or a system host do not apply; `macos-host` and `windows-host` define the same commands. Status SHALL report `RUNNING` or `STOPPED`, and a host that failed SHALL NOT be reported as either.

#### Scenario: No scope given
- **WHEN** a user runs `nestlet daemon install` on macOS or Windows
- **THEN** it installs the host of that user and says so

#### Scenario: Failed host
- **WHEN** the host exited with an error and a user runs `nestlet daemon status`
- **THEN** it reports the failure and the cause the host left, and exits nonzero

#### Scenario: Logs
- **WHEN** a user runs `nestlet daemon logs --follow` on macOS or Windows
- **THEN** it shows the host's log and new entries until the user stops it
