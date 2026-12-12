## Why

Nestlet's Rust API can run an image command and the host exposes unary gRPC leases, but Luqu needs a supported TypeScript consumer library rather than a private copy of that lifecycle. Users also need to enter a microVM from their terminal and see what is running from a second terminal.

## What Changes

- Build a versioned TypeScript client library first, independent of Luqu, for managed local host workspace leases.
- Add actual guest terminal attachment and a CLI with Docker-style `nestlet run [OPTIONS] IMAGE [COMMAND] [ARG...]`; bare `nestlet run` opens the configured default shell in the default local image.
- Add host-scoped inventory: `nestlet ps` and its alias `nestlet list` show active CLI microVMs.
- Keep existing unary RPCs and the Rust captured-output path compatible. No pull, Docker daemon, detach mode, volume flags or remote administration.

## Capabilities

### New Capabilities

- `typescript-workspace-client`: Managed leases over the local Nestlet host socket.
- `workspace-cli`: Local interactive execution and active workspace inventory.

### Modified Capabilities

- `host-workspace-api`: Add local terminal and inventory operations without weakening the existing lease contract.
- `guest-processes`: Add an explicit terminal execution mode without changing existing noninteractive execution.

## Impact

Nestlet owns the library, CLI, compatible host wire changes and guest terminal support. Luqu consumes the versioned client in a later change without depending on the CLI or shipping its own launcher. Package name, distribution and new public/wire boundaries are review points before implementation.
