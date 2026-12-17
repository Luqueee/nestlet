# Design

## Peer check

`UnixListenerStream` yields tokio `UnixStream`s; each has `peer_cred()` (the uid, gid and pid the kernel recorded at connect time). The accept loop wraps the listener in a filter that keeps a connection only when `peer.uid() == geteuid()`, logs one line on stderr for a refused connection (uid, never the contents) and drops it. The comparison is a pure function (`peer_allowed(peer_uid, host_uid)`) so it is unit-tested without a second user.

- Root is not special. A process of another user, root included, is refused; root can reach the machines as the host's user (`sudo -u`).
- A peer whose credentials cannot be read is refused.
- The directory and socket mode checks stay as they are. The peer check does not replace them: it covers a mode relaxed after start and a descriptor passed to another user's process.
- A user namespace does not weaken it: the kernel reports the peer's uid translated into the host's namespace, so a process that maps itself to root inside its namespace still has its real uid.

## What this does not do

Processes of the same user are not told apart. That is the model, not a gap to close here: they can already signal QEMU, read the store and trace the host. A per-machine secret would only prevent accidents and costs a wire and SDK change; it is left out on purpose and can be proposed separately.

## TCP

The host has no TCP listener for gRPC. `DialTCP` in the Go SDK connects with `insecure` credentials, so it is safe only toward a Unix-socket forwarder or tunnel the caller controls on a path it trusts. The comment, the Go README and the operator guide say so. The function keeps its name: renaming a public method for a warning is a breaking change with no gain over documentation.

## Testing

Unit: `peer_allowed` for the same uid, another uid, root and unknown credentials. Integration: the existing host tests and the real conformance suite still connect (same user). The refusal path is covered through the pure function and a stream test that injects credentials, since a second uid cannot be created without privileges.
