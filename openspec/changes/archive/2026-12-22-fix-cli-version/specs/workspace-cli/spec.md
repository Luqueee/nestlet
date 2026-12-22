## ADDED Requirements

### Requirement: CLI version and current error guidance
The CLI SHALL report its own package version without contacting a host when invoked with `--version`. Main help and shell completion SHALL expose the option. Invalid arguments SHALL fail on stderr and direct the user to current help rather than presenting an outdated command list.

#### Scenario: Version without a host
- **WHEN** a user runs `nestlet --version` without a reachable host
- **THEN** the CLI prints `nestlet` and its package version to stdout and exits successfully

#### Scenario: Discover version
- **WHEN** a user requests main help or root command completion
- **THEN** `--version` is included

#### Scenario: Invalid arguments
- **WHEN** a user supplies an unknown command or adds arguments to `--version`
- **THEN** the CLI exits nonzero and directs the user to `nestlet --help` without advertising obsolete commands
