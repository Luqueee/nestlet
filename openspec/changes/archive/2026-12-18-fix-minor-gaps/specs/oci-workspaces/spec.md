## MODIFIED Requirements

### Requirement: Immutable shared cache publication
Verified materialized images SHALL be shared immutably by selected manifest digest, guest platform and transformation version. Publication SHALL be atomic and no-clobber under concurrent preparation; validation SHALL NOT overwrite a preexisting cache entry. A failed or losing preparation SHALL remove only its own staging resources. Automatic cache eviction SHALL be disabled by default; any optional garbage collection SHALL NOT remove a base used by active resources.

#### Scenario: Concurrent preparation
- **WHEN** two preparations use the same verified image concurrently
- **THEN** they use one complete published result or equivalent independently verified result without replacing an existing entry or exposing a partial result

#### Scenario: Removal by the owner
- **WHEN** the owner deletes the state directory holding published cache entries
- **THEN** the deletion succeeds without changing any permission first, because entry directories are owner-private and only their files are read-only

### Requirement: Verified cache reuse
Every reuse of a cached disk SHALL verify it against a record bound to its cache key, using a kernel-verified fs-verity digest when the entry was sealed and a whole-disk hash otherwise. An invalid entry SHALL be rejected without repair or replacement. Entries published by earlier versions (read-only directories) SHALL remain reusable.

#### Scenario: Damaged cache entry
- **WHEN** a cached disk, its record or its seal no longer matches the cache key
- **THEN** reuse fails with an error and the entry is neither modified nor replaced
