# Design

## Context

After phases 1-3 the backend contract is: `Backend::capabilities()`, `Backend::disks()`, and `launch(spec, control_socket) -> Machine` where the machine is a child-process-like handle (`exited`, `terminate`, `diagnostics`, `guest_network_failed`). The runtime owns the control socket listener, the `READY` handshake, gRPC v3, instance directories and cleanup. The Linux agent finds its transport as the virtio port named `nestlet.control` under `/sys/class/virtio-ports`.

What still ties the stack to QEMU on Linux x86-64 (found by mapping the code, not assumed):

- `Host::workspace_config` fixes `Platform::LINUX_X86_64`; `BackendConfig` has only `Qemu`; host JSON and the TS client accept only `qemu`, Linux x64 and `/dev/kvm`.
- `lifecycle` hard-codes `console=ttyS0` in the kernel command line.
- Disk files are named `overlay.qcow2`, `workspace.qcow2`, `disk.qcow2`; the OCI cache key embeds `linux/amd64` and `qcow2`; `nestlet-images` selects only `linux/amd64`.
- Host code uses `/proc/self/fd`, `/proc/sys/kernel/random/uuid`, `renameat_with(NOREPLACE)` and Linux fs-verity ioctls.
- Conformance fixtures and the registry are x86-64/KVM only.

Apple facts used (Apple documentation unless noted):

- `VZLinuxBootLoader` takes a kernel URL, command line and optional initramfs, with `VZGenericPlatformConfiguration`.
- `VZVirtioConsoleDeviceConfiguration` has ports (`VZVirtioConsolePortConfiguration`) with an optional `name`, attached to a `VZSerialPortAttachment`; `VZFileHandleSerialPortAttachment` takes a read and a write file handle.
- The process needs the `com.apple.security.virtualization` entitlement.
- `VZVirtualMachine.stop` is destructive and does not let the guest stop cleanly.
- Not established by Apple documentation: that a named virtio console port is visible in the guest as `/sys/class/virtio-ports/*/name`, the kernel image format VZ accepts, and that clones are accepted as block devices on every volume. These are verified only on hardware (task 7).

## Goals / Non-Goals

**Goals:**
- A second backend that exercises the contract for real: different language boundary, disk format, platform and console.
- No change to the guest agent, control protocol, runtime readiness or cleanup logic to accommodate VZ.
- Everything that can be unit-tested without a Mac is; everything that cannot is labelled.

**Non-Goals:**
- macOS guests, networking, checkpoints, GUI/graphics devices, Rosetta, shared directories.
- Claiming macOS support, performance or isolation properties.
- A generic helper protocol or a second helper for other backends.

## Decisions

**D1. A Swift helper process, not in-process bindings.** The helper (`helpers/vz/`, a Swift package built with `swift build`) is the only code that links Virtualization.framework. A crash or hang there cannot corrupt the runtime; code signing and the entitlement apply to one small binary; the runtime reuses its existing `Child`, stderr capture and kill-on-cleanup model. Rejected: `objc2` bindings in the runtime (the runtime would need the entitlement and signing, the VM's main-queue requirements would leak into runtime threading, and QEMU's "VM is a child" invariant would be lost). Cost: a second language and a macOS-only build step; it is not a Cargo workspace member (`AGENTS.md`: no speculative members). If `architecture-policy.json` requires non-Cargo components to be registered, task 1.1 adds the entry.

**D2. Helper command line, not a protocol.** `nestlet-vz-helper` takes flags only: `--kernel`, `--initramfs`, `--cmdline`, `--cpus`, `--memory-mib`, repeated `--disk <path>[,ro]` in attach order (so root is `vda`, workspace `vdb`, input next), and `--control-socket <path>`. It prints diagnostics to stderr, exits 0 when the guest stops itself, and non-zero with a one-line reason when configuration validation, start or the control connection fails. Terminating the VM is killing the process (the same as QEMU today), which matches `VZVirtualMachine.stop` being destructive anyway. Unknown flags are errors.

**D3. Control channel is a named virtio console port bridged to the runtime's socket.** The helper connects (as a client) to `--control-socket`, which the runtime already listens on for QEMU's `chardev socket`, and gives the connected descriptor to a `VZFileHandleSerialPortAttachment` on a console port named `nestlet.control`. Bytes flow guest port ⇄ runtime socket with no framing change, so `READY`, `START_GRPC_V1` and v3 gRPC are untouched and the agent needs no VZ code. The boot console goes through a second, unnamed console port flagged `isConsole`, attached to the helper's stderr for diagnostics. Rejected: `VZVirtioSocketDevice` (vsock). It would need an agent transport, a connect-direction decision and a host-side forwarder to a Unix socket; none of it buys anything the named port does not already provide. Open risk: whether the guest kernel exposes the port name as the agent expects; if not, the fallback is a vsock transport in the agent behind the platform module, as a new change.

**D4. Backend declares platform and console.** `Capabilities` gains `console: &'static str` (QEMU `ttyS0`, VZ `hvc0`) and `lifecycle` builds `console=<name>` from it. `BackendConfig` gains `Vz { helper: PathBuf }` and `Host::workspace_config` takes the platform from the backend's declaration (QEMU: Linux x86-64, VZ: Linux aarch64) instead of a constant. `HostAssets` keeps its shape; assets are platform-specific files the operator supplies. A backend declaring several platforms is rejected at `Host::new` unless the config selects one; neither current backend declares more than one.

**D5. Raw, cloned disks.** VZ block devices take raw images (no qcow2). `DiskStore::overlay_format` is `Raw` for VZ; `create_overlay` clones the base with `clonefile(2)` and `convert_overlay` (standalone export) clones the overlay. Both fail if cloning is not possible; there is no silent full copy, because the runtime's cost and isolation assumptions rely on O(1) independent clones. The clone is done by the Rust side through `cp -c` (std-only, an external tool like `qemu-img`, argv-testable) rather than adding `libc`/`unsafe` to `nestlet-vmm`; the tool path is a field of the backend so unit tests substitute a stub. Rejected: sparse full copy fallback (hides the cost), APFS-only assumption without checking (clone fails on non-APFS volumes and the error is surfaced). A clone shares extents with the base, so the base image must stay unchanged, which the cache already guarantees (immutable, verified, never modified).

**D6. File names and cache identity follow the backend.** Disk files are named from the overlay format's extension (`.qcow2` / `.raw`). The OCI cache key replaces the literal `linux/amd64` and `qcow2` with the guest platform and the disk format, and the key version is bumped, so QEMU and VZ entries can never be confused. The OCI preparation helper inside the guest is built for the guest architecture and images are selected for the same `linux/<arch>`; a manifest, a config and a helper that disagree fail preparation, as for amd64 today.

**D7. Networking is truthfully absent.** VZ declares `user_network: None`. The existing capability gate already rejects `network` and forwards before any resource exists, and the conformance suite skips those cases with the missing capability. VZ NAT would deliver neither the loopback forward semantics nor a resolver the current `ConfigureNetwork` v3 call assumes; designing that belongs to the phase that also needs it for macOS guests.

**D8. Host portability is a small, explicit layer.** On macOS: the `/proc/self/fd` directory enumeration is replaced by iterating the already open blobs directory through its file descriptor (`rustix::fs::Dir`), instance UUIDs come from the OS random source instead of `/proc/sys/kernel/random/uuid`, no-clobber publication uses `renamex_np(RENAME_EXCL)`, and fs-verity is reported unsupported so entries are verified by whole-disk hash (already the stated fallback in the cache spec). Linux behavior is unchanged and keeps its tests. The exact replacements are chosen per call site in tasks 4.x; each is covered by a unit test that also runs on Linux where possible.

**D9. Evidence boundary.** The default test command and `scripts/verify.sh local` run on Linux and must stay green: they cover the helper's argv construction, the VZ backend against a stub helper, disk cloning argv, platform-parameterized OCI selection and cache keys, and the host config/TS validation. Compiling for `aarch64-apple-darwin` is checked with `cargo check --target` where the toolchain has the target, otherwise stated as unrun. Nothing that boots a VM can be reported as verified without a documented run on Apple Silicon.

## Risks / Trade-offs

- **No Mac in CI or at hand.** The helper, entitlement signing, the kernel format, the named-port assumption and clone behavior are unverified until task 7. Mitigation: tasks 1-6 are written to be verifiable on Linux; task 7 is separate and cannot be ticked off without hardware; docs and specs make no support claim before it.
- **Port naming.** If VZ's console port name does not reach `/sys/class/virtio-ports`, D3 fails at readiness with a timeout and the diagnostics from the guest console. Detected by task 7.1 first.
- **Second language.** Swift adds toolchain and review cost. Kept to one small file set with a flags-only interface so it can be replaced.
- **Unsigned or misconfigured helper.** Without the entitlement VZ refuses to start; the helper reports that reason on stderr and exits non-zero, surfaced as labelled diagnostics.
- **Clones on the wrong volume.** The instance directory and the base must be on one APFS volume; otherwise `create_overlay` fails with the tool's error. The cache directory already must share the temporary directory's filesystem.
- **Guest limits.** The two-VM limit applies to macOS guests, not Linux guests; no limit is assumed here and none is enforced.

## Migration Plan

Additive for QEMU users. Hosts that want VZ add `"backend": {"kind": "vz", "helper": "/abs/path/nestlet-vz-helper"}` and aarch64 assets. Rollback is removing the variant; no data format changes for existing QEMU caches except the bumped cache key (old entries are not matched and are not removed).

## Open Questions

- Does VZ accept the Linux kernel as built by the fixture (uncompressed arm64 `Image` vs compressed)? Settled on hardware in 7.1.
- Is `hvc0` the right console for the VZ guest or does it appear as `ttyAMA0`? Confirmed in 7.1; the declared value changes in one place.
- Does macOS `cp -c` fail, rather than fall back to a full copy, when the volume cannot clone? D5 requires failure and the code adds no fallback of its own, but it relies on the tool; settled in 7.2 (clone a base across volumes and check the tool's behaviour and the disk usage).
- Minimum macOS version to declare. Not asserted until hardware runs; the helper uses only APIs available from macOS 13 (console port names).
