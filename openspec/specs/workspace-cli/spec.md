# workspace-cli Specification

## Purpose

Let a local user enter a fresh Nestlet microVM and inspect active microVMs from another terminal with familiar commands.

## Requirements

### Requirement: Docker-style foreground run

The CLI SHALL accept `nestlet run [OPTIONS] IMAGE [COMMAND] [ARG...]`, with `-i`, `-t` and combined `-it`. Bare `nestlet run` SHALL open the configured shell on the configured default local image with input and a TTY. It SHALL NOT download missing images or substitute another image or shell.

#### Scenario: Enter the default image
- **WHEN** a user runs `nestlet run` on a terminal with valid defaults
- **THEN** a new microVM opens an interactive guest shell and is released on exit

#### Scenario: Use an explicit image and command
- **WHEN** a user runs `nestlet run -it alpine /bin/sh`
- **THEN** the CLI attaches the terminal to the explicit argv without requiring a separator

#### Scenario: Use image command defaults
- **WHEN** a user specifies an image but omits the command
- **THEN** the CLI uses the image's OCI defaults and reports an error if there is no executable

### Requirement: Active VM inventory

`nestlet ps` and `nestlet list` SHALL list the current user's active microVMs on their shared local CLI host, with workspace ID, image and state. Inventory SHALL NOT start a host, reveal arguments or environment, or include separate private hosts.

#### Scenario: Inspect from a second terminal
- **WHEN** a foreground run is active and the owner lists workspaces from another terminal
- **THEN** the listing contains that workspace while active and omits it after confirmed release

#### Scenario: Host unavailable
- **WHEN** a configured host cannot be contacted or the inventory call fails
- **THEN** the CLI reports the failure and exits nonzero rather than displaying a successful empty inventory

### Requirement: Opt in to networking for one foreground run

The CLI SHALL accept `--network` before the image for `nestlet run`. With no image or command, `nestlet run --network` SHALL open the configured default shell. The option SHALL NOT enable networking for later runs, private SDK hosts, or other workspaces. The CLI SHALL fail explicitly if the attached host does not acknowledge the opt-in.

#### Scenario: Enable network on the default shell
- **WHEN** a caller uses `nestlet run --network` with a compatible host and guest
- **THEN** the configured default interactive shell opens in a workspace with outbound networking and DNS

#### Scenario: Use network with explicit arguments
- **WHEN** a caller uses `nestlet run -it --network debian /bin/sh`
- **THEN** the CLI uses the chosen image and explicit guest argv with a terminal and the network opt-in

#### Scenario: Preserve the disconnected default
- **WHEN** a caller next runs `nestlet run` without `--network`
- **THEN** the new workspace is disconnected regardless of previous runs

#### Scenario: An older host does not acknowledge networking
- **WHEN** the caller requests networking and the host does not acknowledge it
- **THEN** the CLI reports the mismatch, closes the attachment and releases its workspace instead of presenting it as network-enabled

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
