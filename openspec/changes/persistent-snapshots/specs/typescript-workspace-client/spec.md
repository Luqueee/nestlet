## MODIFIED Requirements

### Requirement: Distinct system disk source
The builder SHALL accept exactly one of `image`, `system` and `snapshot`, the last a disk Snapshot or its name. System machines SHALL support `seal` rather than `commit`. Successful seal SHALL leave the source stopped with a new private overlay required for any subsequent start. The SDK SHALL reject using an OCI handle as a boot disk or a disk generation as a memory checkpoint.

#### Scenario: Cold start from a sealed disk
- **WHEN** a caller uses `Machine.builder(name).system(await SystemDisk.open(id)).start()`
- **THEN** it starts a new server without restoring RAM or requiring an OCI tag

#### Scenario: Cold start from a snapshot
- **WHEN** a caller uses `Machine.builder(name).snapshot('ready').start()` or `client.createMachine({ snapshot: 'ready' })`
- **THEN** each starts a new machine from that disk snapshot with the same defaults and validation

#### Scenario: Two sources
- **WHEN** a plan names a snapshot together with an image or a system disk
- **THEN** start fails before allocating a machine and identifies the conflicting fields
