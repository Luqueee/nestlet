## MODIFIED Requirements

### Requirement: Only the host's user connects
A user host SHALL serve gRPC only on its Unix socket and SHALL close any connection whose peer user is not the user the host runs as, before reading a request from it. A peer whose credentials cannot be read SHALL be refused.

The access of a system host is defined by `system-host`.

#### Scenario: Same user connects
- **WHEN** a process of the host's user connects to the socket
- **THEN** its requests are served

#### Scenario: Another user is refused
- **WHEN** a connection arrives from a process of another user
- **THEN** the host closes it without serving a request
- **AND** the refusal is logged with the peer's user id and nothing from the connection
