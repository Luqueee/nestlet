## MODIFIED Requirements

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

### Requirement: Volume registry in the database
The registry of volumes SHALL be rows in the database: name, ID, size, state, owner and creation time. A volume SHALL exist if and only if its row is `ready`. Name uniqueness among the volumes of one owner and the host's total quota SHALL be enforced in the transaction that inserts the row.

#### Scenario: Same name from two hosts
- **WHEN** two hosts create the same volume name at once
- **THEN** one creation succeeds and the other fails as already existing

#### Scenario: Same name, two owners
- **WHEN** two users of a system host each create a volume named `data`
- **THEN** both volumes exist and each name opens its owner's volume only

#### Scenario: Quota at the limit
- **WHEN** two hosts create volumes whose sizes together exceed the quota
- **THEN** the sum of the volumes that exist never exceeds the quota
