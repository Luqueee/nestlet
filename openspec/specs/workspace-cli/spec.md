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
