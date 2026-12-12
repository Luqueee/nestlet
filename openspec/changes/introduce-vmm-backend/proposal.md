# Proposal

## Why

The runtime, its configuration and its host JSON are QEMU-shaped: `WorkspaceConfig` and `HostAssets` carry QEMU and `qemu-img` paths, `Workspace` owns a `std::process::Child`, disk overlays are qcow2 by construction, the guest resolver is the literal slirp address `10.0.2.3`, and CPU, memory and KVM are fixed in launch code. A second VM backend (for example Virtualization.framework on macOS) cannot be added without scattering conditionals through lifecycle, resources and configuration. The boundary must exist before any second backend does.

## What Changes

- Add a `nestlet-vmm` workspace crate that defines the backend contract: a machine description (platform, vCPUs, memory, direct-kernel boot, disks, optional user-mode network), declared capabilities, launch, a launched-machine handle and disk preparation. Move the QEMU launch, diagnostics and `qemu-img` code (`src/qemu/`) into it as the only backend.
- Keep guest readiness, the control socket, gRPC control, instance directories and cleanup in the runtime. A backend only has to arrange for the guest control channel to reach the Unix socket the runtime listens on.
- Make vCPU count and memory part of workspace configuration, defaulting to today's fixed 1 vCPU and 256 MiB.
- Validate guest platform, host forwards and resources against the backend's declared capabilities before any instance resource is created.
- Take the guest resolver address from the backend's declared user-mode network instead of a literal in the control code.
- **BREAKING**: `WorkspaceConfig` and `HostAssets` lose `qemu` and `qemu_img` and gain a backend selection; `Resources::prepare*` take the backend's disk preparation instead of a `qemu-img` path.
- **BREAKING**: host JSON configuration moves `assets.qemu` and `assets.qemu_img` into a required `backend` section (`{"kind": "qemu", ...}`); the old keys are rejected. The TypeScript launcher option `host.assets.qemu`/`qemuImg` becomes `host.backend`.
- Not changed: guest control protocol (v1, v2), host gRPC (`nestlet.host.v1`), CLI flags, OCI behavior, QEMU's actual command line for existing configurations.

## Capabilities

### New Capabilities

- `vm-backends`: how a VM backend is selected and configured, what it declares, which checks run before resources exist, and the lifecycle guarantees that hold for every backend.

### Modified Capabilities

- `workspace-lifecycle`: preserve the QEMU launch failure scenario and cover failure from other backends.
- `oci-workspaces`: the workspace DNS fallback uses the resolver the backend declares for its user-mode network.

## Impact

`crates/nestlet-runtime` (`lifecycle`, `resources`, `control`, `host`, `host_grpc`, `guest_oci`, `lib.rs`), a new `crates/nestlet-vmm`, `architecture-policy.json` and workspace members, `packages/client` (`model`, `host/config`, `host/startup`, tests, README), `docs/runtime/README.md`, `README.md`, and the existing unit and ignored real-QEMU tests that build `WorkspaceConfig`/`HostAssets`. Unpublished crates and client: no compatibility promise exists, but any private launcher or `host.json` must be regenerated. Only Linux x86-64 with QEMU/KVM has been exercised; this change claims nothing about other hosts.
