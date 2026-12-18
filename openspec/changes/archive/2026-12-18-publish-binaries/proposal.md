# Proposal

## Why

`nestlet setup` installs the guest assets, but the CLI and the host still have to be built from a checkout (Rust, `protoc`, the locked dependencies). The owner asked on 2026-12-18 that Nestlet be installable without cloning the repository. The existing release `v0.1.0` carries only the guest assets and its tag predates host fixes, so nothing is attached to it.

## What Changes

- Version 0.2.0 for every crate in `crates/`; the guest assets are rebuilt and `guest-assets.json` repinned (kernel, boot and blank disks are unchanged; the initramfs differs because the agent and `nestlet-oci-prepare` carry the crate version).
- `scripts/release/binaries.ts` (`bun run release:binaries`) builds `nestlet` and `nestlet-host` for `x86_64-unknown-linux-musl`, static and stripped, reproducibly, into `nestlet-<version>-x86_64-linux-musl.tar.gz` with a `.sha256` file.
- `install/install.sh`, a POSIX `sh` installer that verifies the SHA-256 before installing.
- `guest-assets.yml` builds the tarball on pull requests that touch its inputs and, on tags `v*`, publishes assets, tarball, checksums and `install.sh` from one release job.
- The CLI's request id uses `getrandom(2)` on Linux: the libc crate has no `getentropy` for musl.
- README and development docs describe the installer and the release procedure.

## Capabilities

### Modified Capabilities
- `host-installation`: binaries are published with each release; the install script verifies downloads.

## Impact

`crates/*/Cargo.toml`, `Cargo.lock`, `crates/nestlet-runtime/guest-assets.json`, `crates/nestlet-runtime/src/cli.rs`, `scripts/release/`, `install/`, `.github/workflows/guest-assets.yml`, README, `docs/development/README.md`. A new release must be published from a tag `v0.2.0`; nothing changes for v0.1.0.
