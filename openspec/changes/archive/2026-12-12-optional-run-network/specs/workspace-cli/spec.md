## ADDED Requirements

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
