# Spec Delta

## MODIFIED Requirements

### Requirement: Host discovery without configuration
The CLI SHALL connect to `--host` or `NESTLET_HOST` when given and otherwise to the standard socket `$XDG_RUNTIME_DIR/nestlet/host.sock`. It SHALL NOT read `host.json` or `NESTLET_CONFIG`, SHALL NOT spawn a host, and SHALL keep checking that the socket and its directory are private and owned by the user. When nothing answers, it SHALL fail naming `nestlet daemon install` and starting `nestletd` in the foreground.

#### Scenario: Standard socket
- **WHEN** a user runs any command with no flags, environment or files
- **THEN** it connects to the standard socket

#### Scenario: Nothing answers
- **WHEN** the socket does not exist or no systemd unit answers it
- **THEN** the CLI exits nonzero with a message naming `nestlet daemon install` and the foreground host command

#### Scenario: Insecure socket
- **WHEN** the socket or its directory is not private to the user
- **THEN** the CLI refuses to connect and says why

