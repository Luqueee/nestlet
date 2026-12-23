# cli-presentation-completion

## ADDED Requirements

### Requirement: Machine name completion
Bash, Zsh and Fish completion SHALL offer the caller's machine names where `exec`, `start`, `stop`, `rm`, `snapshot` and `fork` take a machine, asking the host the command would use. `exec` and `stop` SHALL offer running machines and `start` stopped ones. A machine whose name is empty, starts with `-` or has characters other than letters, digits, `.`, `_` and `-` SHALL be offered by its short ID. The request SHALL end within one second, and a failure SHALL offer nothing and print nothing.

#### Scenario: Complete a running machine
- **WHEN** `web` is running, `old` is stopped and the user presses Tab after `nestlet exec `
- **THEN** the shell offers `web` and not `old`

#### Scenario: Another host on the line
- **WHEN** the line starts with `nestlet --host SOCKET exec `
- **THEN** the names come from that host

#### Scenario: No answer
- **WHEN** the host is stopped, refuses the caller or does not answer
- **THEN** the prompt returns within one second without names or error text

#### Scenario: Unsafe name
- **WHEN** a machine is named `$(id)` or `my web`
- **THEN** its short ID is offered instead and the shell executes nothing

#### Scenario: Command inside the machine
- **WHEN** the machine of `nestlet exec web ` is already written
- **THEN** machine names are not offered for the words after it

## MODIFIED Requirements

### Requirement: Safe shell completion
The CLI SHALL complete commands and options in Bash, Zsh and Fish without a daemon connection. No completion SHALL request privileges, call systemd or start, stop or change a machine. The release installer SHALL install and activate completion for the available supported shells in future sessions, keep existing shell configuration, and refresh it on reinstall. Incomplete or invalid words SHALL have no side effects.

#### Scenario: Complete nested command
- **WHEN** completion is requested for `nestlet daemon` or an applicable option
- **THEN** supported subcommands and options are suggested for that shell without contacting or managing the host

#### Scenario: Completion under restricted environment
- **WHEN** completion runs without a daemon, terminal or elevated privileges
- **THEN** it returns available static suggestions without a password prompt or privileged call

#### Scenario: Install and upgrade shell completion
- **WHEN** the user installs or upgrades Nestlet using the release installer
- **THEN** installed Bash, Zsh and Fish can complete Nestlet commands in new sessions without manual activation
- **AND** existing shell configuration is retained and repeated installation does not duplicate startup entries
- **AND** generated completion is refreshed from the verified release CLI

#### Scenario: Completion generation fails
- **WHEN** completion generation fails during installation
- **THEN** the installer reports the failure and does not modify existing binaries or shell configuration
