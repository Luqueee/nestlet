# host-socket-access Specification

## Purpose

Restrict the host's gRPC socket to the user the host runs as, and document that access model, so no other local user can drive machines through it.

## Requirements

### Requirement: Only the host's user connects
A user host SHALL serve gRPC only on its Unix socket, or on its named pipe on Windows. On Linux and macOS it SHALL close any connection whose peer user is not the user the host runs as, before reading a request from it. A peer whose credentials cannot be read SHALL be refused.

The access of a system host is defined by `system-host`.

#### Scenario: Same user connects
- **WHEN** a process of the host's user connects to the socket
- **THEN** its requests are served

#### Scenario: Another user is refused
- **WHEN** a connection arrives from a process of another user
- **THEN** the host closes it without serving a request
- **AND** the refusal is logged with the peer's user id and nothing from the connection

### Requirement: The access model is documented
The operator guide and the SDK documentation SHALL state that the boundary is the host's user and its socket, that processes of the same user are not distinguished, and that a TCP connection has no authentication and is only for a transport the caller trusts.

#### Scenario: A reader looks for the model
- **WHEN** a reader opens the operator guide section on what is enforced
- **THEN** it names the directory and socket modes, the peer check and the lack of authorization between processes of the same user

### Requirement: Private endpoint on Windows
A Windows host SHALL serve gRPC only on a local named pipe whose name depends on the user, which only that user can open and which refuses connections from the network. It SHALL fail to start when a pipe of that name already exists. The CLI SHALL refuse a pipe that its own user does not own, before sending a request.

#### Scenario: Another user of the computer
- **WHEN** another standard user opens the pipe
- **THEN** Windows denies access and the host serves nothing to them

#### Scenario: Pipe taken by another user
- **WHEN** another user created a pipe with that name before the host started
- **THEN** the host fails to start naming the pipe, and the CLI refuses to connect to it

#### Scenario: Access over the network
- **WHEN** a client on another computer opens the pipe with the user's own credentials
- **THEN** the connection is refused
