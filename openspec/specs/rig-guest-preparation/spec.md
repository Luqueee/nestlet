# rig-guest-preparation Specification

## Purpose

Ensure real rig scenarios run with guest assets derived from the source under test without altering the configured lab.

## Requirements

### Requirement: Prepare current guest assets before scheduling
A real rig run SHALL prepare and verify its required guest agent, image-workload initramfs and guest helpers against the source under test before scheduling any scenario. It SHALL identify the prepared inputs in its report and SHALL NOT use stale assets as a fallback.

#### Scenario: An agent changes
- **WHEN** guest-agent source changes after an earlier run
- **THEN** the next run prepares a new guest containing that agent before running scenarios
- **AND** the report identifies the new prepared assets

#### Scenario: A guest helper changes
- **WHEN** a guest-side helper used by image workloads changes
- **THEN** the next run prepares the corresponding current helper and image-workload initramfs

### Requirement: Generate a portable conformance OCI fixture
The rig SHALL generate its own baseline x86-64 OCI conformance fixture from the current checked-in workload and recipe, without implicit downloads. It SHALL use this fixture in the derived lab and SHALL NOT read, replace or modify a configured OCI archive. Remote-only nodes SHALL receive the built workload and recipe without needing a compiler.

#### Scenario: Configured archive is incompatible or absent
- **WHEN** the configured OCI archive is absent or incompatible with a selected node
- **THEN** the rig uses its generated portable fixture for conformance
- **AND** any configured archive remains unchanged

#### Scenario: Fixture source changes
- **WHEN** the checked-in OCI recipe changes or the workload source produces a different binary
- **THEN** the next run prepares a new fixture identity and validates it before scheduling

### Requirement: Preserve configured disks
Preparation SHALL use isolated derived system and build disks that retain the configured disks' contents and roles. It SHALL NOT change, replace or delete the configured inputs or unrelated store data.

#### Scenario: Both disk roles are configured
- **WHEN** the rig prepares system and build disks
- **THEN** both derived disks contain the current agent
- **AND** the system disk retains its workload environment and the build disk retains its build tools
- **AND** the original disks and store remain unchanged

### Requirement: Reuse only verified complete assets
The rig SHALL reuse a prepared fixture only when its verified identity covers all inputs affecting its content. Concurrent runs and interrupted preparation SHALL NOT publish a partial fixture as ready.

#### Scenario: Matching inputs
- **WHEN** all fixture inputs match an already verified complete fixture
- **THEN** the run reuses it without rebuilding it

#### Scenario: Concurrent or interrupted preparation
- **WHEN** two runs prepare the same fixture or one preparation is interrupted
- **THEN** no run uses an incomplete fixture
- **AND** a later run can complete preparation without changing the configured lab

### Requirement: Fail closed and report prerequisites
If preparation, portability verification or required prerequisites fail, the rig SHALL stop before scheduling scenarios and identify the failing asset and cause. It SHALL NOT download guest assets implicitly.

#### Scenario: Missing build prerequisite
- **WHEN** a required compiler or guest-build input is absent
- **THEN** the rig reports the missing prerequisite and exits unsuccessfully before running scenarios

#### Scenario: Unsupported source disk
- **WHEN** the rig cannot update a configured guest safely
- **THEN** it reports that disk and leaves it unchanged
- **AND** it does not run with the old guest

### Requirement: Synchronize and clean up prepared fixtures
Selected nodes SHALL receive the same verified prepared fixture identities, and scenario isolation and configured resource budgets SHALL still apply. The rig SHALL clean up its own temporary preparation processes and files on failure or cancellation.

#### Scenario: Local and remote execution
- **WHEN** selected local and remote nodes run scenarios
- **THEN** each uses the matching prepared fixture identities
- **AND** no scenario starts on a node with a mismatch

#### Scenario: Preparation is cancelled
- **WHEN** preparation is cancelled or times out
- **THEN** its temporary processes and files are cleaned up
- **AND** unrelated guests and lab assets remain untouched

### Requirement: Reclaim inactive managed remote copies
The rig SHALL protect managed remote copies until their workers stop, including after disconnect. It SHALL keep the two newest inactive complete copies and reclaim older marked copies only under exclusive nonblocking protection. It SHALL fail before scheduling if protection is unavailable and SHALL NOT delete configured inputs, local caches, old unmarked copies or unrelated files.

#### Scenario: Simultaneous runs use different copies
- **WHEN** concurrent runs use different managed copies and cleanup runs
- **THEN** neither active copy is deleted
- **AND** old inactive marked copies beyond the two newest inactive copies are reclaimed

#### Scenario: Cancellation with active workers
- **WHEN** a coordinator disconnects while remote workers still use a copy
- **THEN** the copy remains protected until those workers have stopped
- **AND** later cleanup can reclaim it

#### Scenario: Unknown or unsafe cache contents
- **WHEN** an unmarked directory, symbolic link or unrelated file exists in or beside the cache
- **THEN** cleanup leaves it unchanged
- **AND** the configured input files and local cache remain unchanged

#### Scenario: Copy protection is unavailable
- **WHEN** the rig cannot establish the required copy protection
- **THEN** it stops before scheduling scenarios
- **AND** it does not delete the copy
