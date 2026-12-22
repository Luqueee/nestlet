# Proposal

## Why

Nestlet's disk-image volumes cannot expose an existing host directory or let multiple machines work on the same files. Named directory volumes make that workflow available through the host's API without allowing machines to choose arbitrary host paths.

## What Changes

- **BREAKING:** Replace image-backed volumes and their size-based API with named directory volumes. `nestlet volume create NAME` creates a host-managed directory; optional `--path DIR` registers an existing host directory. Mount by name. No automatic migration or deletion of old images is authorized.
- Allow multiple machines to mount a directory volume concurrently, with explicit per-mount read-only or read-write access and configurable guest-visible owner UID/GID (default 0:0). Removing a volume unregisters it and never deletes its directory or contents.
- Offer an explicit choice for snapshots and forks with directory mounts: reuse the live directory or create independent copies. A copy is not an atomic point-in-time snapshot of arbitrary concurrent writers; communicate that limit and reject operations that cannot meet the specified contract.
- Serve Linux QEMU mounts using virtiofsd, with automatic caching, and add virtio-fs support to the guest. Package a pinned virtiofsd in the SDK engine; expose missing or unsupported prerequisites as errors.
- Preserve per-user resource ownership in a system host; serving and registering directories must not grant more host access than the owning user has. The root daemon and dedicated-user alternative are not changed here.
- Update the shared gRPC contract, CLI, Go and TypeScript SDKs, documentation, and real and fake conformance coverage. A VZ implementation is out of scope; unsupported backends reject directory mounts explicitly.

## Capabilities

### New Capabilities

- `shared-directory-volumes`: Named host-directory registration, access, sharing and copy behavior.

### Modified Capabilities

- `machine-volumes`: Replace image volume and exclusive-lease requirements with directory volume semantics.
- `machine-checkpoints`: Define snapshot and fork behavior for shared or independently copied directory mounts.
- `host-state`: Store directory registrations without image size and quota semantics; preserve directories during recovery.
- `sdk-bundled-engine`: Include and validate the virtiofsd dependency in the bundled engine.

## Impact

Breaking changes affect persisted volume records, RPC messages, both SDKs, the CLI and existing volume callers. This also affects host privilege boundaries, QEMU, guest kernel and agent, engine packaging, and operator documentation. Existing image data must never be destroyed as a side effect of upgrading. QEMU continues to run as the host's current identity; this change does not solve the broader root-daemon risk.
