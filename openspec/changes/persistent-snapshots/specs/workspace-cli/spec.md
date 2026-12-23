## ADDED Requirements

### Requirement: Snapshot commands
The CLI SHALL provide `nestlet snapshot MACHINE NAME [--memory]`, which saves the disk unless `--memory` is given, `nestlet run --snapshot NAME [COMMAND [ARG...]]`, `nestlet snapshots` and `nestlet snapshots rm NAME`. They SHALL use the machines API. The listing SHALL show name, kind, image, creation time and size, aligned on a terminal and tab-separated otherwise.

#### Scenario: Save and start again
- **WHEN** a user saves a machine with `nestlet snapshot web ready`, removes it and runs `nestlet run -it --snapshot ready /bin/sh`
- **THEN** the shell runs in a new machine with the saved files

#### Scenario: Command after a snapshot
- **WHEN** a user runs `nestlet run --snapshot ready alpine`
- **THEN** `alpine` is the command to run in the new machine, not an image

#### Scenario: Remove a snapshot
- **WHEN** a user runs `nestlet snapshots rm ready`
- **THEN** it disappears from `nestlet snapshots` and machines started from it keep running
