## ADDED Requirements

### Requirement: Terminal type for guest PTY sessions

The CLI SHALL propagate a usable terminal type when allocating a guest PTY. It SHALL preserve a valid non-empty local `TERM` and use `xterm` when it is absent or invalid. It SHALL NOT forward the rest of the caller environment or change configured or explicit command selection. Non-PTY runs SHALL NOT acquire a CLI-provided terminal type.

#### Scenario: History with the configured Debian shell
- **WHEN** a terminal user enters a Debian profile configured to use Bash interactively, types a command and presses Up at the next prompt
- **THEN** Bash recalls the command without printing a literal escape sequence

#### Scenario: An explicit command uses a TTY
- **WHEN** the user runs an explicit command requesting a PTY
- **THEN** the CLI preserves argv and the program receives the usable terminal type

#### Scenario: Piped command
- **WHEN** a command runs without a PTY
- **THEN** the CLI does not add or override `TERM`
