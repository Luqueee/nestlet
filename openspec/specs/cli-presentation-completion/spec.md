# cli-presentation-completion Specification

## Purpose

Make the CLI readable and discoverable without changing process or machine-readable behavior.

## Requirements

### Requirement: Compact discoverable help
The main help SHALL present a short title and description, logically grouped commands with one concise line per command, brief hints and examples. Nested `--help` SHALL provide complete command syntax and options without removing functionality. Help SHALL wrap reasonably at narrow terminal widths without truncating names or content and remain understandable without color. The intentionally revised help text is not byte-compatible with previous help.

#### Scenario: Main and nested help
- **WHEN** a user requests main help and `nestlet daemon install --help`
- **THEN** main help is compact and grouped and nested help fully describes relevant options and examples

#### Scenario: Narrow or monochrome terminal
- **WHEN** help is displayed at a narrow width or without color
- **THEN** all names, options and content remain readable and untruncated, with hierarchy conveyed by text as well as color

### Requirement: Consistent stream-aware output
Nestlet-owned CLI output SHALL use consistent lightweight styling across help, status, errors, lists, daemon messages and Nestlet-formatted log decorations: green success, orange warnings, red failures and discreet secondary detail. ANSI styling SHALL be enabled independently per stream only when that stream is a TTY and `NO_COLOR` is absent. Structured or otherwise pipe-consumed output SHALL remain parseable and uncolored.

#### Scenario: Mixed terminal and redirected streams
- **WHEN** stderr is a TTY but stdout is piped, or vice versa
- **THEN** each stream independently follows its own TTY state and the piped stream has no added ANSI bytes

#### Scenario: Color disabled
- **WHEN** `NO_COLOR` is set
- **THEN** Nestlet adds no ANSI styling to either stream and severity remains understandable in text

#### Scenario: Machine output
- **WHEN** a list is piped
- **THEN** list output remains parseable and uncolored

#### Scenario: Formatted logs and failures
- **WHEN** Nestlet adds decorations to daemon logs or reports a CLI error
- **THEN** the same stream-aware styling applies without rewriting raw journal payloads

#### Scenario: Log presentation on a terminal
- **WHEN** daemon logs are displayed on a color-capable terminal
- **THEN** each available journal record has a muted timestamp, a fixed-width uppercase component badge using green or orange/red as appropriate, and a readable original message; missing metadata is not invented

### Requirement: Machine inventory
The inventory SHALL show `NAME`, `STATUS`, `IMAGE`, `UPTIME` and `RESOURCES` in that order, using the ID when a name is absent. On a terminal, columns SHALL line up whatever the length of their content. Running and stopped SHALL be distinguishable with and without color. The changed columns and exact output SHALL be documented as an intentional compatibility change.

#### Scenario: Running and stopped machines
- **WHEN** inventory includes a running named machine and a stopped unnamed machine
- **THEN** the table has the specified column order, shows the running machine's uptime and available guest usage, uses the stopped machine's ID as its name and shows `—` for unavailable measurements and stopped uptime

#### Scenario: Long values
- **WHEN** a name or image is longer than its column header
- **THEN** every row and the header stay aligned on a terminal

### Requirement: Guest resource consumption
The inventory SHALL report actual guest CPU and memory consumption, not assigned resources or host hypervisor consumption. CPU SHALL be the percentage of total guest vCPU capacity over two samples; memory SHALL be `MemTotal - MemAvailable`. The host SHALL expose measurements through its authorized machines API with bounded collection time. Unavailable measurements SHALL show `—`, not a fabricated value or zero.

#### Scenario: Guest CPU and memory
- **WHEN** two valid guest CPU samples and guest memory statistics are available
- **THEN** inventory shows CPU utilization over the sample interval as a percentage of total vCPU capacity and guest memory use as `MemTotal - MemAvailable`

#### Scenario: Metrics are unavailable
- **WHEN** a running guest is unresponsive, lacks the required data, or uses an older host or agent without measurements
- **THEN** inventory still lists the other machines within a bounded wait and displays `—` for each unavailable value

#### Scenario: Metrics respect machine access
- **WHEN** a caller requests metrics for a machine it is not authorized to access
- **THEN** the host denies access under the existing machine authorization rules and exposes no guest measurements

### Requirement: Machine uptime
Uptime SHALL represent elapsed monotonic time since the host observed the last successful start or restore, not guest kernel uptime or machine creation time. Stopped machines and machines without a known start time SHALL show `—`.

#### Scenario: Machine restarts or restores
- **WHEN** a machine starts again or is restored from a snapshot
- **THEN** its host-observed uptime starts again rather than using the previous run's creation time or guest kernel uptime

### Requirement: Preserve process behavior
Guest process output SHALL pass through byte-for-byte, including PTY behavior. Existing command semantics, stdout versus stderr boundaries and exit codes SHALL be preserved except for the expressly documented command, help and inventory changes.
 
#### Scenario: Guest output
- **WHEN** a guest emits arbitrary bytes in PTY or non-PTY mode
- **THEN** guest bytes and exit status are unchanged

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
