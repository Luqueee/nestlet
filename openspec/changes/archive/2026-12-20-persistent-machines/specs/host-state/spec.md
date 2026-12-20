## ADDED Requirements

### Requirement: Machine registry
The database SHALL register every machine the host can keep: ID, name, image reference and digest, state, whether its last stop was clean, owner and creation time, and the complete request that created it. A name SHALL be unique among registered machines of the store. The disks of a registered machine SHALL live under `<store>/machines/`, and a registered machine SHALL exist if and only if its row is `kept`.

#### Scenario: Name taken by another host
- **WHEN** a host creates a detached machine whose name a kept machine of another host on the same store already has
- **THEN** the creation fails as already existing and nothing is created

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
