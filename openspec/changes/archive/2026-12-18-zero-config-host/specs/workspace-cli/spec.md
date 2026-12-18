## MODIFIED Requirements

### Requirement: Docker-style foreground run

The CLI SHALL accept `nestlet run [OPTIONS] IMAGE [COMMAND] [ARG...]`, with `-i`, `-t` and combined `-it`. Bare `nestlet run` SHALL open `/bin/sh` on the `alpine` image with input and a TTY. A missing image SHALL be pulled by the host under its registry policy when the machine starts; the CLI SHALL NOT substitute another image or shell.

#### Scenario: Enter the default image
- **WHEN** a user runs `nestlet run` on a terminal
- **THEN** a new microVM opens an interactive guest shell on `alpine`, pulling it first if the catalog lacks it, and is released on exit

#### Scenario: Use an explicit image and command
- **WHEN** a user runs `nestlet run -it alpine /bin/sh`
- **THEN** the CLI attaches the terminal to the explicit argv without requiring a separator

#### Scenario: Use image command defaults
- **WHEN** a user specifies an image but omits the command
- **THEN** the CLI uses the image's OCI defaults and reports an error if there is no executable

### Requirement: Active VM inventory

`nestlet ps` and `nestlet list` SHALL list the current user's active microVMs on their shared local CLI host, with machine ID, image and state. Inventory SHALL NOT spawn a host process itself (a host held by systemd socket activation MAY start when the CLI connects), reveal arguments or environment, or include separate private hosts.

#### Scenario: Inspect from a second terminal
- **WHEN** a foreground run is active and the owner lists machines from another terminal
- **THEN** the listing contains that machine while active and omits it after confirmed release

#### Scenario: Host unavailable
- **WHEN** a configured host cannot be contacted or the inventory call fails
- **THEN** the CLI reports the failure and exits nonzero rather than displaying a successful empty inventory

### Requirement: Opt in to networking for one foreground run

The CLI SHALL accept `--network` before the image for `nestlet run`. With no image or command, `nestlet run --network` SHALL open the default shell on the default image. The option SHALL NOT enable networking for later runs, private SDK hosts, or other machines. The CLI SHALL fail explicitly if the host does not offer NAT networking (the host's `nat` setting, off by default).

#### Scenario: Enable network on the default shell
- **WHEN** a caller uses `nestlet run --network` with a compatible host and guest
- **THEN** the default interactive shell opens in a machine with outbound networking and DNS

#### Scenario: Use network with explicit arguments
- **WHEN** a caller uses `nestlet run -it --network debian /bin/sh`
- **THEN** the CLI uses the chosen image and explicit guest argv with a terminal and the network opt-in

#### Scenario: Preserve the disconnected default
- **WHEN** a caller next runs `nestlet run` without `--network`
- **THEN** the new machine is disconnected regardless of previous runs

#### Scenario: An older host does not acknowledge networking
- **WHEN** the caller requests networking and the host does not offer NAT networking
- **THEN** the CLI reports the refusal and starts no machine instead of presenting it as network-enabled

## ADDED Requirements

### Requirement: Host discovery without configuration
The CLI SHALL connect to `--host` or `NESTLET_HOST` when given and otherwise to the standard socket `$XDG_RUNTIME_DIR/nestlet/host.sock`. It SHALL NOT read `host.json` or `NESTLET_CONFIG`, SHALL NOT spawn a host, and SHALL keep checking that the socket and its directory are private and owned by the user. When nothing answers, it SHALL fail naming `nestlet setup` and starting `nestlet-host` in the foreground.

#### Scenario: Standard socket
- **WHEN** a user runs any command with no flags, environment or files
- **THEN** it connects to the standard socket

#### Scenario: Nothing answers
- **WHEN** the socket does not exist or no systemd unit answers it
- **THEN** the CLI exits nonzero with a message naming `nestlet setup` and the foreground host command

#### Scenario: Insecure socket
- **WHEN** the socket or its directory is not private to the user
- **THEN** the CLI refuses to connect and says why
