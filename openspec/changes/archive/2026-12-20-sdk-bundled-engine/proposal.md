# Proposal

## Why

An application that uses a Nestlet SDK today needs the host to have `nestlet-host`, QEMU, `qemu-img`, passt, e2fsprogs, OVMF and the guest assets installed first (`nestlet setup`, a distribution package manager). That is the main thing between `npm install nestlet` and a running microVM, and it makes the SDK unusable in a fresh CI runner, a container or a developer's laptop without a setup step. An SDK that brings its own engine removes every requirement except what no package can give: access to `/dev/kvm`.

## What Changes

- **An engine artifact per release.** A new file `nestlet-engine-<version>-x86_64-linux.tar.gz` next to the host tarball (gzip, so the Go SDK needs no new dependency). It holds a static `nestlet-host`, static `qemu-system-x86_64` (KVM only), `qemu-img`, `passt`, `mkfs.ext4` (a copy of `mke2fs`, as a package cannot carry links) and `debugfs`, the OVMF firmware, the guest assets of that version, the license texts and the exact source references of every third-party program. It has a SHA-256 and a build attestation. The third-party programs are built from SHA-256 pinned sources in an image pinned by digest, and packing is deterministic.
- **`nestlet-host --engine DIR`** (and `NESTLET_ENGINE`). The host looks for its tools, firmware and guest assets in the engine directory before `PATH`, `/usr/sbin` and the installed locations. Without the flag nothing changes.
- **The SDKs fall back to the engine.** A client with no `socketPath` resolves its host as before: the shared socket, then `nestlet-host` on `PATH` (a system install always wins), and now, last, the engine. TypeScript finds it in the optional npm package `@nestlet/engine-linux-x64`. Go downloads it on first use into `$XDG_CACHE_HOME/nestlet/engine/<version>/`, checking the SHA-256 pinned in the SDK before it extracts or runs anything. The `nestlet setup` message remains when no engine can be found.
- **One version.** The engine version is the host version the SDK is compatible with. The TypeScript SDK depends on that exact version; the Go SDK pins its digest in source. An SDK release needs its engine published first.
- **What does not change.** The API of both SDKs, the host's wire contract, the CLI and `nestlet setup`. KVM access stays a requirement, and the host keeps refusing without it with a clear message. Only Linux x86-64, like the host.

## Capabilities

### New Capabilities
- `sdk-bundled-engine`: the engine layout, its verification, how the host uses it and how each SDK finds it.

### Modified Capabilities
- `host-installation`: the engine directory and the engine published with each release.
- `typescript-workspace-client`: the resolution order gains the engine, and a download in Go is allowed only for it.
- `sdk-releases`: an SDK release requires its engine.

## Impact

- New: `.github/workflows/engine.yml`, `scripts/engine/{build,pack}.sh`, the `--engine` handling in `crates/nestlet-runtime` (`host.rs`, `install.rs`, `host_grpc.rs`), `sdks/typescript/src/host/managed.ts`, `sdks/go/src/local_host.go` plus an `engine.go`, a package `sdks/typescript-engine/` for npm.
- Release: each host release now builds and publishes the engine and the npm package; the SDK release workflows check that they exist.
- Distribution and legal: redistributing QEMU, passt and e2fsprogs (GPL) needs a source offer, notices and a license review by the owner before the first publication.
- Tests: the real suite and the rig run with an empty `PATH` and only the engine; a clean VM with QEMU, passt, OVMF and e2fsprogs removed runs both SDKs.
