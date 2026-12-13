# Proposal

## Why

Phase 4 (`add-vz-linux-backend`) runs Linux aarch64 workspaces on Apple Silicon through Virtualization.framework (VZ). It deliberately left out macOS guests. Running macOS inside a Nestlet machine needs things Linux does not: a platform description made of a hardware model, auxiliary storage and a machine identifier, an installed disk instead of a kernel and initramfs, a guest agent that runs on Darwin, and a control channel that does not rely on a Linux console port. Phase 5 delivers the smallest slice that proves a macOS guest can sit behind the existing backend contract; networking and state save/restore stay in phase 6.

## What Changes

- Add a macOS guest to the VZ backend: one machine boots from a user-supplied, sealed **macOS bundle** (installed disk, auxiliary storage, hardware model, manifest with SHA-256 digests). Each workspace gets its own copy-on-write clone of the disk and auxiliary storage and its own machine identifier; the bundle is never modified.
- Add the guest platform `macos/aarch64` to the platform model (`Os::MacOs`, `OS_MACOS` on the wire). Guest control stays v3 and stays additive: a macOS guest negotiates that platform and advertises only the capabilities it implements (guest-root processes; no workspace root, proxy env, foreground I/O, statistics or DNS).
- Add a Darwin agent: a `platform/macos` implementation in `nestlet-agent` that speaks control v3, started by a LaunchDaemon baked into the bundle.
- Carry the control channel over a virtio socket (vsock): the guest agent connects out to a host port, the helper bridges that stream to the runtime-owned control socket, and readiness bytes and the protocol are the same as with QEMU and VZ-Linux.
- Replace the kernel-oriented boot fields of the machine description with a boot description that is either direct Linux boot or a macOS bundle; a backend rejects boot kinds it does not declare. A backend's console becomes optional (a macOS guest has no kernel command line).
- Select the guest OS in the VZ host configuration (`"guest": "linux" | "macos"`, default `linux`), so one backend instance still declares exactly one guest platform and existing configurations keep working unchanged.
- Document and script bundle preparation (restore-image install, first-boot account setup, agent installation, seal). The runtime does not download restore images, install macOS or create bundles.
- Register the macOS guest in the conformance suite (`NESTLET_TEST_BACKEND=vz` with a macOS guest and bundle) for the cases its declared capabilities cover; everything else is skipped by name.
- **BREAKING (internal Rust API)**: `MachineSpec` carries a boot enum instead of `DirectBoot` fields; `Capabilities::console` becomes optional. No wire-visible change except the new `OS_MACOS` enum value.
- Not changed: `nestlet.host.v1`, CLI flags, the TypeScript client, QEMU's machine, OCI preparation.

## Out of scope

- Guest networking (NAT, forwards, DNS) and any network-dependent feature on macOS guests: phase 6.
- VM state save/restore, checkpoints, clock correction after restore: phase 6.
- OCI images, workspace/input disks, foreground attach and guest statistics on macOS guests. They have no macOS meaning here and are not declared.
- Exposing macOS workspaces through `nestlet.host.v1`, the CLI or the TypeScript client; phase 5 is runtime-level (Rust API and conformance).
- Intel macOS guests, QEMU/KVM macOS guests (an earlier QEMU-based approach was archived and reverted) and macOS hosts other than Apple Silicon.
- Automating Setup Assistant beyond what the framework's own first-boot provisioning offers, downloading or redistributing restore images or bundles, any licensing or entitlement claim about running macOS guests, a minimum macOS version.

## Capabilities

### New Capabilities

- `macos-guest`: the macOS aarch64 guest: bundle integrity, per-instance machine identity and disks, boot, the vsock control channel, the Darwin agent's advertised capabilities, the concurrent-guest limit, declared capabilities and the evidence that may be claimed.

### Modified Capabilities

- `vz-backend`: guest OS selection in the host configuration; platform and console declaration (console optional); truthful capabilities for the macOS guest; non-support list and conformance requirement updated.
- `vm-backends`: the machine description carries a backend-checked boot description.
- `guest-control`: negotiation reports the macOS platform; the runtime refuses workspace-root and other undeclared operations for a guest that does not advertise them.

## Impact

`crates/nestlet-vmm` (`Os`, `Platform`, boot enum, `Capabilities`, bundle manifest verification, `vz` launch args), `crates/nestlet-protocol` (`Os` enum value), `crates/nestlet-agent` (`platform/macos`, vsock transport, Darwin process execution), `crates/nestlet-runtime` (host config, lifecycle for non-OCI guests, readiness over the bridged stream, conformance registry), `helpers/vz` (macOS machine configuration, vsock bridge), new `scripts/macos-bundle/` and docs. Needs an Apple Silicon Mac with an installed restore image for anything beyond unit tests; CI has no such runner, so hardware evidence is recorded by hand as in phase 4.
