## MODIFIED Requirements

### Requirement: Optional host configuration
The host SHALL start with no configuration file, applying a default to every field. The file is for the operator of a shared host: limits, bridges, NAT (allowed by default), registries, build, tool and firmware overrides and the store location. Machines SHALL always be served; the former `system` fields are top-level. A present file SHALL be validated strictly: unknown, removed and former fields SHALL be rejected naming the replacement. The CLI and SDKs SHALL NOT read it.

#### Scenario: No file
- **WHEN** the host starts with no configuration file
- **THEN** it serves machines with the documented defaults, pulling allowed from Docker Hub only, no bridges, NAT allowed (needs passt) and no build

#### Scenario: Operator limits
- **WHEN** the file sets `max_machines` and `registries`
- **THEN** those values apply and every other field keeps its default

#### Scenario: Removed fields
- **WHEN** the file contains `images`, `default_image`, `default_shell` or a `system` section
- **THEN** the host rejects it, names the replacement for each and starts nothing

#### Scenario: Invalid present file
- **WHEN** the file exists but is not valid
- **THEN** the host fails to start instead of falling back to defaults
