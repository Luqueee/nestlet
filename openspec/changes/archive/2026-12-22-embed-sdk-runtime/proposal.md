# Proposal

## Why

Applications using Nestlet currently select or launch a separate daemon and can unexpectedly use an older system host. The SDK should instead behave like an embedded library: run its compatible Rust runtime in the application's process, without installing a daemon or leaving Nestlet runtime state on disk by default.

## What Changes

- **BREAKING:** Make in-process embedded execution the default for the TypeScript and Go SDKs. Explicit external host connections remain available; the CLI and system daemon retain their existing roles.
- Expose one versioned native C ABI over shared Rust runtime logic; thin Node-API and Go/cgo adapters use the same contract without a daemon, gRPC loopback, or SDK-to-daemon socket. QEMU and required helpers remain owned child processes.
- Reuse the canonical API description to generate models, converters and error reasons, keeping idiomatic language adapters small and reproducible. Evaluate UniFFI for future SDKs without assuming it supports TypeScript and Go or committing to a new generator.
- Ship version-matched native libraries, QEMU, firmware and guest assets as SDK installation artifacts. Do not fetch or install a host on first use.
- Keep runtime state, images, overlays, snapshots and temporary artifacts ephemeral by default, using volatile storage; explicit user-selected persistent resources remain possible. Report limitations around swap, OS logs and abnormal termination rather than claiming secure erasure.
- Preserve the existing SDK machine semantics and external-host transport, with explicit handling of operations incompatible with an ephemeral lifetime. Extend shared conformance and real-VM verification to the embedded path.
- Let embedded clients import a user-selected, standalone QCOW2 system disk into volatile storage by path, ID and role, without modifying the source. Imported disks support the existing system-machine snapshot and fork operations for the lifetime of the client; explicit external hosts do not acquire a local import operation.

## Capabilities

### New Capabilities

- `sdk-embedded-runtime`: in-process runtime, native bindings, isolated ephemeral lifecycle and explicit host selection.

### Modified Capabilities

- `typescript-workspace-client`: default client resolution and backend requirements become embedded-first; explicit host remains supported.
- `sdk-bundled-engine`: replace the daemon-based engine and persistent first-use Go cache with version-matched embedded artifacts.
- `sdk-releases`: publish and verify the version-matched native artifacts instead of requiring a daemon engine package.
- `sdk-conformance`: exercise both SDKs in embedded mode as well as existing external-host modes.
- `sdk-generation`: share runtime behavior and generate reusable language-specific models and reason tables while retaining idiomatic handwritten adapters.
- `sdk-layout`: document the common ABI, generation, packaging and conformance contract for adding a language.

## Impact

Affects runtime ownership and storage, QEMU lifecycle, TypeScript and Go SDK transports and distribution, CI and release artifacts. Linux x86-64 with usable KVM is the only embedded target proposed here; no new platform support or security guarantee is asserted. SDK default host selection and the fate of ephemeral resources at client shutdown change; remote and shared hosts require explicit selection.
