# Design

## Context

QEMU knowledge is concentrated in `nestlet-runtime/src/qemu/` (launch, diagnostics, `qemu-img` helpers and the readiness wait, about 500 lines) but leaks through the rest of the runtime:

- `WorkspaceConfig.qemu`/`qemu_img` and `HostAssets.qemu`/`qemu_img`; host JSON `assets.qemu`/`qemu_img`; TypeScript `assets.qemu`/`qemuImg` and a `/dev/kvm` check.
- `Workspace` stores a `std::process::Child`, a conversion `Child`, QEMU stderr and serial diagnostics, and kills the child itself.
- `Resources::prepare*` takes a `qemu-img` path and creates qcow2 overlays; `Workspace::finish_workspace_disk` converts with `qemu-img`.
- `control.rs` sends the resolver `10.0.2.3` (QEMU's slirp forwarder); `NetworkConfig.forwards` is `hostfwd` semantics.
- `-enable-kvm -cpu host -m 256 -smp 1` are literals in launch code.

The guest side is already backend-neutral: the agent finds a virtio port and speaks gRPC after `NESTLET_READY_V1` and `START_GRPC_V1`, and the runtime's readiness wait needs only a Unix listener and child liveness. The existing lifecycle unit tests drive `Workspace::start` with stub shell scripts standing in for QEMU and already assert parts of its command line (`networking_is_opt_in_and_rules_reach_qemu`).

## Goals / Non-Goals

**Goals:**
- One place where a VM backend is defined, so a second backend is an additional implementation and not a change to lifecycle, resources or configuration.
- Behavior-preserving for QEMU: same guest machine, same readiness contract, same failure text for QEMU failures.
- Capability and resource checks that run before any instance resource exists.

**Non-Goals:**
- No second backend, no macOS, no aarch64 or HVF implementation; the QEMU backend declares only Linux x86-64 with KVM.
- No change to guest protocol versions, `nestlet.host.v1`, CLI flags or OCI materialization.
- No exposure of vCPUs and memory through host JSON, gRPC or CLI; the host keeps the defaults.
- No replacement of `kernel`/`initramfs` configuration with a general boot description; one boot style exists.
- No move of `mkfs.ext4`: it belongs to OCI preparation, not to a VM backend.

## Decisions

**D1. One new crate, `nestlet-vmm`, with the QEMU backend as a module.** It depends only on `std`. It holds the machine description, capabilities, backend and machine interfaces, disk preparation and `qemu::*`. A crate per backend is deferred until a second real backend exists; `AGENTS.md` forbids speculative workspace members. Policy: classification `vmm`, one allowed edge `nestlet-runtime -> nestlet-vmm`, none to `nestlet-protocol` (readiness stays in the runtime, which already depends on it).

**D2. The contract is a launched process plus a Unix socket the runtime owns.** A backend implements:
- `capabilities()`: supported platforms (OS and architecture), whether user-mode networking exists and its guest DNS address, and whether host forwards are supported.
- `disks()`: create a private overlay over a base, and publish an overlay as a standalone image.
- `launch(spec, control_socket)`: start the machine so its guest control channel connects to `control_socket`, and return a machine handle.

The machine handle exposes only primitives: non-blocking `exited()`, `terminate()`, labelled `diagnostics()` and `guest_network_failed()`. The runtime keeps the listener, the `READY` handshake, gRPC, bounded reaping loops, instance directories and cleanup. Rejected alternative: the backend owns readiness and returns a connected stream; it would duplicate the handshake and its error mapping in every backend. Keeping the runtime side means a future backend only has to bridge its own transport (for example vsock) to that socket.

**D3. Dynamic dispatch, `Arc<dyn Backend>` in `WorkspaceConfig` and `Host`.** Phase one has two implementations: QEMU and a test backend in runtime tests that declares another platform and a different resolver. That is the justification for an interface and not for a one-variant enum. Calls are per workspace, so virtual dispatch costs nothing that matters.

**D4. Machine description.** `MachineSpec { platform, resources, boot, disks, network }`. `Platform` is OS plus architecture; `Os` has `Linux`, `Arch` has `X86_64` and `Aarch64` (non-exhaustive). The second architecture exists so that unsupported-platform rejection is a real, testable path against QEMU, which declares only x86-64. `boot` is direct kernel plus initramfs plus kernel command line. Disks carry role (root, workspace, input), format (qcow2, raw) and read-only. `MachineResources { cpus, memory_mib }` defaults to 1 and 256; zero is invalid. The type is named to avoid the runtime's existing `Resources` (instance directory resources).

**D5. QEMU command line is built by a pure function** from the machine description and tool paths, separate from spawning. Stub-script lifecycle tests stay; new tests compare the produced argv for the default offline, network with and without forwards, workspace disk, input disk and comma-in-path cases against argv recorded from the current code before the refactor (tasks 1.1). Escaping of `,` in paths moves with it unchanged.

**D6. Disk preparation is an interface, not a path.** `Resources::prepare*` accept the backend's disk preparation. The current tuple `ImageError` (stage, path, error, optional child, cleanup error) becomes a named struct with the same content: the optional child is how the runtime bounds reaping of a stuck `qemu-img`, and that contract must not be lost.

**D7. Capabilities replace literals.** `control.rs` takes the resolver from the backend's declared user-mode network. Host-forward and platform checks join the existing loopback/port validation at the top of `Workspace::start_inner`, before `Resources::prepare`. QEMU declares: Linux x86-64; user-mode network with DNS `10.0.2.3`; host forwards supported.

**D8. Configuration cutover, no aliases.**
- Rust: `WorkspaceConfig` drops `qemu`, `qemu_img`; gains `backend: Arc<dyn Backend>` and `resources: MachineResources`. `HostAssets` drops them; gains `backend: BackendConfig` (`Qemu { qemu: Option<PathBuf>, qemu_img: Option<PathBuf> }`, unset tools resolved on `PATH` as today, with today's missing-tool error). `mkfs_ext4` stays in assets.
- Host JSON: required `"backend": {"kind": "qemu", "qemu"?: ..., "qemu_img"?: ...}` next to `assets`; `assets` still uses `deny_unknown_fields`, so the old keys fail. Absent backend is an error, not a default, so a future backend is never selected by omission.
- TypeScript: `host.backend: { kind: 'qemu', qemu?, qemuImg? }` replaces `assets.qemu`/`qemuImg`; the `/dev/kvm` access check applies when the kind is `qemu`.

**D9. Diagnostics keep their text for QEMU.** The machine handle reports a backend name (`QEMU`); the runtime formats `"{name} stderr: …"` and launch errors as before, so existing assertions on failure text keep passing.

## Risks / Trade-offs

- **Regression in the cleanup state machine.** `Workspace` juggles the VM child, a conversion child, diagnostics, a cleanup thread and directory-identity checks (`lifecycle.rs`, about 540 lines). Mitigation: existing lifecycle and resource unit tests must pass with unchanged assertions; the argv comparison from D5; the ignored real-QEMU tests run on the documented KVM host before merge. A changed assertion needs an explicit reason in the commit.
- **Interface designed against one real implementation.** The test backend catches coupling to QEMU-isms but cannot prove the abstraction fits Virtualization.framework. Accepted: the interface is small, and a later change may reshape it with its second real backend in hand.
- **Breaking host JSON and launcher options.** Unpublished and without a compatibility promise, but any private `host.json` or launcher must be regenerated. Mitigation: strict rejection with a clear message, and the README migration note.
- **Interface rigidity from `Arc<dyn Backend>`** (`Debug`, `Send + Sync` bounds on config types that derive `Debug`/`Clone` today). Handled by requiring those bounds on the interface.

## Migration Plan

Single cutover, no compatibility shims. Land crate, runtime, host configuration and TypeScript client together so the repository never builds with two configuration shapes. After release: regenerate `host.json`/launcher options; restart an installed host only when no workspace is active. No package publication or tag change.
