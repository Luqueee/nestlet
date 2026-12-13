# Proposal

## Why

The runtime now runs behind a backend contract (`nestlet-vmm`), a shared conformance suite and a transport-agnostic guest control v3, but QEMU/KVM on Linux x86-64 is still the only backend and the only host. The end goal is to run Nestlet workspaces on Apple Silicon Macs with Virtualization.framework (VZ). Phase 4 delivers the smallest slice of that: a **Linux aarch64 guest on a macOS aarch64 host**. It proves the contract with a second, genuinely different backend before macOS guests are attempted.

## What Changes

- Add a VZ backend to `nestlet-vmm` that launches a signed Swift helper process (`nestlet-vz-helper`, outside the Cargo workspace) per machine. The helper builds a `VZVirtualMachineConfiguration` (direct Linux boot, virtio block disks, a named virtio console port) and runs it. The runtime sees an ordinary child process, so liveness, termination, diagnostics and cleanup keep their current shape.
- Reuse the guest control channel unchanged: the helper attaches a virtio console port named `nestlet.control` to a connection to the runtime-owned Unix socket. The Linux agent already finds that port by name; no vsock and no protocol change. Hardware showed the agent must read and write the port with blocking calls on threads instead of an `AsyncFd` (design D3).
- Add raw copy-on-write disks for VZ: workspace overlays are APFS clones of a raw base; export of a standalone image is an independent clone. Disk file names and the OCI cache key follow the backend's disk format.
- Make the guest platform and the console device a property of the backend (the QEMU backend declares Linux x86-64 and `ttyS0`; VZ declares Linux aarch64 and `hvc0`) instead of constants in `Host` and `lifecycle`.
- Parameterize OCI selection and the cache key by guest platform (`linux/amd64` or `linux/arm64`).
- Make the host crates build and run on macOS aarch64: replace the Linux-only `/proc` reads and `RENAME_NOREPLACE` use, and treat fs-verity as absent (whole-disk hash verification).
- Add `vz` to the host JSON `backend` section, the TypeScript client (`host.backend`, platform check) and the conformance registry.
- Declare, truthfully, no user network and no host forwards for VZ in this phase; requests for them are rejected before any resource exists.
- **BREAKING**: `Capabilities` gains a guest console name; `DiskStore` naming and `Host`'s platform selection change; `BackendConfig` and the host JSON `backend` union gain a `vz` variant. Existing QEMU configurations keep working unchanged.
- Not changed: guest control protocol (v3), `nestlet.host.v1`, CLI flags, QEMU's guest machine and command line.

## Out of scope

- macOS guests (phases 5-6), `Boot::MacOs`, Darwin agent.
- NAT/forwarding networking on VZ (phase 6).
- VM state save/restore and `from_checkpoint` (phase 6). Apple gates `saveMachineState` on `validateSaveRestoreSupport()`; third-party projects run it for headless Linux guests, but this change neither relies on nor claims it.
- Running VZ in CI: no Apple Silicon runner exists. Everything that needs a Mac is a clearly separated, explicitly unverified task.

## Capabilities

### New Capabilities

- `vz-backend`: the Virtualization.framework backend: its guest machine, control bridge, process ownership, raw copy-on-write disks, declared capabilities, platform-aware OCI preparation, macOS host support and the evidence it may claim.

### Modified Capabilities

- `oci-workspaces`: guest selection follows the guest platform the backend declares instead of fixed Linux/amd64.
- `typescript-workspace-client`: adds backend-specific host requirements (`vz` on macOS aarch64; `qemu` where `/dev/kvm` applies) as a new requirement.

## Impact

`crates/nestlet-vmm` (new `vz` module, `Capabilities`, disk naming), `crates/nestlet-runtime` (`host`, `host_grpc` config, `lifecycle` console argument, `resources`/`guest_oci` file names and cache key, Linux-only calls), `crates/nestlet-images` (platform selection, `/proc/self/fd`, rename), `packages/client` (`model`, `host/config`, `host/startup`, README), a new Swift package for the helper, aarch64 guest fixtures, `crates/nestlet-runtime/tests/conformance` (registry, harness), `README.md`, `docs/runtime/README.md`, `architecture-policy.json` if the policy requires the helper to be registered. Unpublished crates and client: no compatibility promise. Only Linux x86-64 with QEMU/KVM has been exercised so far; this change claims nothing about macOS until a documented run on Apple Silicon exists.
