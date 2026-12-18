## MODIFIED Requirements

### Requirement: Active VM inventory

`nestlet ps` and `nestlet list` SHALL list the current user's active microVMs on their shared local CLI host, with machine ID, image and state. Inventory SHALL NOT start a host, reveal arguments or environment, or include separate private hosts.

#### Scenario: Inspect from a second terminal
- **WHEN** a foreground run is active and the owner lists machines from another terminal
- **THEN** the listing contains that machine while active and omits it after confirmed release

#### Scenario: Host unavailable
- **WHEN** a configured host cannot be contacted or the inventory call fails
- **THEN** the CLI reports the failure and exits nonzero rather than displaying a successful empty inventory

### Requirement: Opt in to networking for one foreground run

The CLI SHALL accept `--network` before the image for `nestlet run`. With no image or command, `nestlet run --network` SHALL open the configured default shell. The option SHALL NOT enable networking for later runs, private SDK hosts, or other machines. The CLI SHALL fail explicitly if the host does not offer NAT networking (`system.nat`).

#### Scenario: Enable network on the default shell
- **WHEN** a caller uses `nestlet run --network` with a compatible host and guest
- **THEN** the configured default interactive shell opens in a machine with outbound networking and DNS

#### Scenario: Use network with explicit arguments
- **WHEN** a caller uses `nestlet run -it --network debian /bin/sh`
- **THEN** the CLI uses the chosen image and explicit guest argv with a terminal and the network opt-in

#### Scenario: Preserve the disconnected default
- **WHEN** a caller next runs `nestlet run` without `--network`
- **THEN** the new machine is disconnected regardless of previous runs

#### Scenario: An older host does not acknowledge networking
- **WHEN** the caller requests networking and the host does not offer NAT networking
- **THEN** the CLI reports the refusal and starts no machine instead of presenting it as network-enabled
