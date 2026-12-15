# api-linting Specification

## Purpose

Checks over the API description so that a defect, an undocumented element or a wire-breaking edit is found before any SDK or host is built from it.

## Requirements

### Requirement: Pinned checks over the description
The repository SHALL run a format check, a lint and a design lint over every file under `api/` using tools pinned to an exact version, with one command that works locally and in CI.

#### Scenario: A badly formatted file
- **WHEN** a file under `api/` differs from its canonical format
- **THEN** the format check fails and names the file

#### Scenario: A tool version changes
- **WHEN** a pinned tool version is changed
- **THEN** the change appears in a reviewed file and the checks run with the new version before merge

### Requirement: Every rule decision is written down
A rule that is disabled or excepted SHALL carry a reason in the configuration, and a rule that is enabled SHALL have no unexplained finding.

#### Scenario: A disabled rule without reason
- **WHEN** the configuration disables a rule or exempts an element with no reason
- **THEN** a repository check fails and names the entry

#### Scenario: A new finding
- **WHEN** an edit introduces a finding of an enabled rule
- **THEN** CI fails and names the file, line and rule

### Requirement: Public elements are documented
Every service, method, message, field and enum value of the public API SHALL have a comment, because comments become SDK documentation.

#### Scenario: A field without comment
- **WHEN** a field is added without a comment
- **THEN** the design lint fails on that field

### Requirement: Wire compatibility is checked
A change that removes or renumbers a field, changes a field type or removes a method SHALL fail CI against the merge base unless the commit records an explicit acknowledgement with its reason.

#### Scenario: Removing a field
- **WHEN** a field present on the base branch is removed
- **THEN** the breaking-change check fails and names the field

#### Scenario: Adding a field
- **WHEN** an optional field is added
- **THEN** the breaking-change check passes

### Requirement: Rules that change the wire are decided one at a time
Enabling a rule whose fix changes message types or names SHALL be a separate change with its host, generator and SDK updates, not a side effect of turning the linter on.

#### Scenario: Integer timestamps
- **WHEN** the timestamp rule is enabled
- **THEN** the same change updates the host, the generator and every SDK and records the wire break
