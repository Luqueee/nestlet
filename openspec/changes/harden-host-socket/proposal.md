# Proposal

## Why

The host's only access control is the filesystem: it refuses to start unless the socket directory is owned by its user with mode `0700`, and it leaves the socket at `0600` (`crates/nestlet-runtime/src/host_grpc.rs`, `bind`). That keeps other users out, but the service itself checks nothing about who connects: if the directory mode is relaxed after start, or the descriptor reaches another process, any peer can exec in, destroy or take any machine by id. The Go SDK also offers `DialTCP`, which connects without TLS or credentials, and nothing says that the host never listens on TCP and that a proxy in front of it would be unauthenticated.

A per-machine secret was considered and left out: a process of the same user can already kill the QEMU processes, read the disk store and trace the host, so it would prevent accidents between tools, not attacks, and it would change the wire and both SDKs.

## What Changes

- The host checks the peer credentials (`SO_PEERCRED`) of every connection on its Unix socket and closes any connection whose user is not the host's own, before any request is read. Defense in depth behind the directory and socket modes.
- State in the Go SDK (`DialTCP` comment) and in the READMEs and the operator guide that the host serves only a Unix socket, that TCP has no authentication, and that `DialTCP` is meant for a tunnel or proxy the caller trusts.
- Record the threat model in the operator guide: the boundary is the user and the socket; there is no authorization between processes of the same user.

No wire change, no SDK API change, no new configuration.

## Capabilities

### New Capabilities
- `host-socket-access`: who may connect to the host's socket and what the documentation says about other transports.

### Modified Capabilities
- None.
