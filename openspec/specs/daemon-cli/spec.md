# daemon-cli Specification

## Purpose

Define explicit local systemd host installation and operation for system and user instances.

## Requirements

### Requirement: Explicit host scope and privilege
The CLI SHALL expose `nestlet daemon install`, `status`, `start`, `stop`, `restart` and `logs`, default to the system instance and accept `--user` on each. Unprivileged system installation SHALL verify the matching official release's signed provenance within Nestlet and request sudo for the verified bytes, without requiring GitHub CLI. The CLI SHALL NOT manage remote hosts or execute a user-writable executable with privileges. It SHALL disclose that a compromised CLI can alter sudo requests.

#### Scenario: Explicit unprivileged user installation
- **WHEN** a user runs `nestlet daemon install --user` with its prerequisites
- **THEN** it installs the user host without requiring root or modifying system units

#### Scenario: System install without privilege
- **WHEN** an unprivileged user requests system installation
- **THEN** Nestlet verifies the matching official release's signed provenance, requests sudo and installs only the verified release without requiring GitHub CLI

#### Scenario: Sudo restricted PATH
- **WHEN** the user's CLI is only in `~/.local/bin` and sudo excludes it from PATH
- **THEN** the automatic flow succeeds without asking sudo to locate or execute that user-writable CLI and without changing secure_path

#### Scenario: Verification or authorization fails
- **WHEN** provenance is missing or invalid, the release is unavailable, sudo is missing or authorization is denied
- **THEN** installation fails nonzero without executing an unverified binary or claiming success

#### Scenario: Verified bytes are changed
- **WHEN** another process tries to replace the downloaded release after verification but before privileged extraction
- **THEN** the privileged process cannot consume different bytes from those verified
 
#### Scenario: Privileged CLI invoked from unsafe source
- **WHEN** a user has already invoked a user-writable CLI with sudo and requests system installation
- **THEN** the CLI refuses before persistent changes and explains the trusted protected-path alternative, without claiming it prevented its own invocation

#### Scenario: Old command
- **WHEN** `nestlet setup` is invoked
- **THEN** it fails as an unrecognized command and migration guidance identifies `nestlet daemon install` and `--user`

### Requirement: Daemon naming and safe migration
The host executable SHALL be named `nestletd` and the systemd units SHALL be `nestletd.socket` and `nestletd.service`. Existing system and user socket paths SHALL remain unchanged. Installing units SHALL refuse to proceed when old units are active, enabled or cannot be inspected; it SHALL NOT stop old units or running machines automatically.

#### Scenario: Existing daemon is active
- **WHEN** installation detects an active or enabled old `nestlet.socket` or `nestlet.service`
- **THEN** it refuses before persistent changes and directs the operator to an explicit migration that warns of VM interruption

#### Scenario: Old daemon has been disabled
- **WHEN** old units are inactive and disabled and the operator runs installation
- **THEN** installation creates the `nestletd` units without changing the existing socket path

#### Scenario: No systemd changes requested
- **WHEN** installation uses `--no-units`
- **THEN** it does not inspect or change either generation of units

### Requirement: Concise daemon status
Status SHALL show scope and a concise `READY`, `RUNNING` or `STOPPED` state. `--verbose` SHALL additionally distinguish socket and service states. Failed, unknown or inaccessible unit states SHALL not be reported as healthy.

#### Scenario: Socket-activated idle host
- **WHEN** the socket is active and the service is inactive
- **THEN** status reports `READY`, and `status --verbose` also reports both unit states without describing the host as failed solely because the service is inactive

#### Scenario: Running and stopped hosts
- **WHEN** the service is active, or both service and socket are inactive
- **THEN** status respectively reports `RUNNING` or `STOPPED`, with the selected scope

#### Scenario: Failed or unknown unit
- **WHEN** a unit is failed or its state cannot be determined
- **THEN** status reports the problem rather than presenting it as `READY`, `RUNNING` or `STOPPED`

### Requirement: Socket-aware lifecycle
The CLI SHALL manage the chosen systemd manager's existing `nestletd.socket` and `nestletd.service`. Start SHALL start the socket; stop SHALL stop the socket before the service; restart SHALL stop both then start the socket. Stop and restart SHALL warn that VMs may be interrupted or destroyed.

#### Scenario: Stop prevents reactivation
- **WHEN** stop succeeds with a running host
- **THEN** the chosen socket and service are stopped in that order and the CLI warns about affected VMs

#### Scenario: Restart with guests
- **WHEN** restart is requested with running VMs
- **THEN** it warns of interruption, stops the socket and service, starts the socket, and reports any failed step without claiming VM survival

#### Scenario: Manager fails
- **WHEN** systemd is unavailable, permission is denied, or a unit operation fails
- **THEN** the command exits nonzero and identifies the failing manager or operation; it does not report success or change scope

#### Scenario: Noninteractive execution
- **WHEN** a daemon command runs without a terminal
- **THEN** it reports errors through its normal streams and exit status without prompting; only system installation may request noninteractive sudo

### Requirement: Host journal access
`nestlet daemon logs` SHALL display the chosen host service's journal and `--follow` SHALL follow new entries until stopped, using the corresponding system or user journal without elevation or scope fallback.

#### Scenario: Follow user logs
- **WHEN** `nestlet daemon logs --user --follow` is run
- **THEN** entries for the user service are streamed and termination stops following

#### Scenario: Journal inaccessible
- **WHEN** journal access is denied or journalctl is unavailable
- **THEN** logs exits nonzero with an actionable diagnostic and does not request privileges automatically

### Requirement: Only a user host outside Linux
On macOS and Windows `nestlet daemon` SHALL manage only the current user's host, with or without `--user`, and SHALL refuse `--linger`. There the requirements that name systemd, its journal, sudo or a system host do not apply; `macos-host` and `windows-host` define the same commands. Status SHALL report `RUNNING` or `STOPPED`, and a host that failed SHALL NOT be reported as either.

#### Scenario: No scope given
- **WHEN** a user runs `nestlet daemon install` on macOS or Windows
- **THEN** it installs the host of that user and says so

#### Scenario: Failed host
- **WHEN** the host exited with an error and a user runs `nestlet daemon status`
- **THEN** it reports the failure and the cause the host left, and exits nonzero

#### Scenario: Logs
- **WHEN** a user runs `nestlet daemon logs --follow` on macOS or Windows
- **THEN** it shows the host's log and new entries until the user stops it
