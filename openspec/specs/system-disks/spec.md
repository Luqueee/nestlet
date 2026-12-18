# system-disks Specification

## Purpose

Boot full Linux systems from sealed disks and reproduce each run from an immutable generation, independently of OCI workspaces and memory checkpoints.

## Requirements

### Requirement: Full system profile
`Machine.builder(name).system(disk)` SHALL select a host-approved bootable system disk instead of an OCI image. A capable host SHALL boot the guest with its own kernel, systemd as PID 1 and the Nestlet agent as a service on a private control channel independent of guest IP. It SHALL distinguish boot, agent and address readiness. Timeouts SHALL identify the failed stage and bound cleanup.

#### Scenario: Independent systems
- **WHEN** two machines start from the same prepared disk
- **THEN** each reports systemd as PID 1, a distinct machine ID and SSH host identity, and independent service and filesystem state

#### Scenario: Firewall interrupts the guest
- **WHEN** guest rules block SSH or change routes
- **THEN** the controller can still observe and stop the machine through the private channel

### Requirement: Sealed disk generations
`SystemDisk.open(id)` SHALL resolve an authorized immutable local QCOW2 generation. `vm.seal(name)` SHALL cleanly shut down the guest, confirm backend exit, verify the offline disk and publish a new immutable child with its parent. It SHALL return a disk handle, not an OCI image or RAM checkpoint. No writable handle SHALL alias published data.

#### Scenario: Seal a stage
- **WHEN** every machine of a set seals successfully
- **THEN** a named stage maps each role to its new generation, retaining the previous stage and provenance

#### Scenario: Interrupted or inconsistent stage
- **WHEN** a shutdown requires force or one seal fails before publication
- **THEN** no incomplete set becomes selectable, the previous stage remains valid and partial resources are reported without deleting referenced ancestors

#### Scenario: Unsafe backing chain
- **WHEN** a disk has a missing, altered, cyclic, over-depth or externally addressed backing dependency
- **THEN** the host rejects it before launch without resolving unapproved paths or remote resources

### Requirement: Cold start isolation
Every start SHALL boot from a fresh private overlay on the selected generation, with fresh volatile VM state and no captured RAM. Destroy SHALL discard only machine-owned state after confirmed termination. Removal of a generation required by descendants or active machines SHALL be refused. A restart of the same handle SHALL NOT be presented as a fresh start.

#### Scenario: Repeated start
- **WHEN** a first machine creates a file and a live process, changes firewall rules and exits, then a second starts from the same generation
- **THEN** the second has a new boot ID, the sealed files and rules, and none of the first's changes or processes

#### Scenario: Failure teardown
- **WHEN** one machine of a set fails during startup
- **THEN** the others are cleaned up or reported as unresolved and no prior generation is modified
