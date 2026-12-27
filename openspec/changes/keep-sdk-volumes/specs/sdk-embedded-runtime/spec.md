# Spec Delta

## ADDED Requirements

### Requirement: Default operations keep their runtime while they hold resources
The TypeScript operations that need no client SHALL keep their embedded runtime open while it holds a machine, a memory snapshot or a volume registration that they created, and SHALL close it once it holds none. Images and disk snapshots SHALL NOT keep it open. A volume registration alone SHALL NOT keep the application from exiting.

#### Scenario: Use a volume in later operations
- **WHEN** an application creates a volume, then opens it by name, mounts it in a machine, writes to it from the guest and removes it after destroying the machine
- **THEN** every operation succeeds and the written file is visible in the volume directory while the volume is registered

#### Scenario: Duplicate name
- **WHEN** an application creates a volume with the name of one it still has registered
- **THEN** the operation fails with already-exists and the existing registration is unchanged

#### Scenario: Volume outlives its machine
- **WHEN** the only machine that mounted a volume is destroyed
- **THEN** the volume can still be opened and mounted in another machine

#### Scenario: Refused removal
- **WHEN** removing a volume fails because a machine has it mounted
- **THEN** the registration and its data remain and the runtime stays open

#### Scenario: Last resource released
- **WHEN** an application removes its last volume and holds no machine or memory snapshot
- **THEN** the runtime closes, deleting a directory that it created for a volume
- **AND** a directory supplied by the application remains with its contents

#### Scenario: Exit with a registered volume
- **WHEN** an application ends without removing a volume
- **THEN** the process exits on its own, and a later run sees neither the registration nor the data of a directory the runtime created
- **AND** a directory supplied by the application remains with its contents
