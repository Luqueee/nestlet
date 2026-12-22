## MODIFIED Requirements

### Requirement: Opt in to networking for one foreground run

The CLI SHALL accept `--network` before the image for `nestlet run`. With no image or command, `nestlet run --network` SHALL open the default shell on the default image. The option SHALL NOT enable networking for later runs, private SDK hosts, or other machines. The CLI SHALL fail explicitly if the host refuses NAT networking (`"nat": false`, or no passt; NAT is allowed by default) and SHALL report the host's reason.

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

#### Scenario: The host says why it refuses networking
- **WHEN** the caller requests networking on a host without passt, or with `"nat": false`
- **THEN** the CLI prints the host's reason (`install the passt package`, or `remove "nat": false from host.json`), exits nonzero and starts no machine
