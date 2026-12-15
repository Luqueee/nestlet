# api-layout Specification

## Purpose

The description is divided so that each file has one subject and a size a reviewer can read, without changing what the API is.

## Requirements

### Requirement: One subject per file
A service SHALL live in its own file with no message definitions, and messages SHALL be grouped by domain (machine, network, volume, snapshot, image, files, build, system disk, capabilities), each in one file.

#### Scenario: A new domain message
- **WHEN** a message about volumes is added
- **THEN** it is defined in the volume file, not in the service file

### Requirement: Size ceiling
No file under `api/` SHALL exceed 250 non-blank lines.

#### Scenario: An oversized file
- **WHEN** a file exceeds the ceiling
- **THEN** a repository check fails and names the file and its length

### Requirement: Layout does not change consumers
Splitting files SHALL NOT change the package, the message or service names, the field numbers or the public API of any generated SDK.

#### Scenario: Regeneration after a split
- **WHEN** the files are split and every SDK is regenerated
- **THEN** the public API and the unit tests of the TypeScript SDK pass unedited, and the breaking-change check reports no wire difference
