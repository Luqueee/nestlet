# Spec Delta

## MODIFIED Requirements

### Requirement: Host discovery without configuration
The CLI SHALL connect to `--host` or `NESTLET_HOST` when given and otherwise to the standard socket (see `system-host`). It SHALL NOT read `host.json` or `NESTLET_CONFIG`, SHALL NOT spawn a host, and SHALL keep checking who owns the socket and its directory. When nothing answers, it SHALL fail naming `nestlet daemon install` and starting `nestletd` in the foreground.

#### Scenario: Standard socket
- **WHEN** a user runs any command with no flags, environment or files
- **THEN** it connects to the standard socket

#### Scenario: System and user host both present
- **WHEN** a system host and a user host of the same user both answer
- **THEN** the command uses the system host

#### Scenario: Nothing answers
- **WHEN** the socket does not exist or no systemd unit answers it
- **THEN** the CLI exits nonzero with a message naming `nestlet daemon install` and the foreground host command

#### Scenario: Insecure socket
- **WHEN** the socket or its directory can be changed by someone other than its owner, or the owner is not root (system socket) or the user (user socket)
- **THEN** the CLI refuses to connect and says why
