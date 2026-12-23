# Proposal

## Why

An embedded SDK runtime keeps images, disks and snapshots in RAM. With the published 0.7.1 SDK, starting a machine from `python` peaked at 3,505 MiB of storage during preparation and held 1,610 MiB once running; writing 300 MiB in the guest raised that to 1,911 MiB. Large images can exhaust the application's memory.

## What Changes

- Image preparation shares the layers it already has instead of copying them, and releases each intermediate file as soon as the next step no longer needs it. This also applies to the installed host.
- **BREAKING (behavior):** embedded runtimes keep disks, image layers and snapshots in unnamed files under `/var/tmp` by default. The kernel frees them when the runtime closes or its process dies. Small runtime state stays in RAM.
- TypeScript and Go gain an explicit in-memory mode that keeps today's guarantee of not writing runtime data to disk.
- When disk storage is unavailable, the operation fails and names the in-memory option. It never switches mode by itself.
- The documentation states that data in disk mode reaches the filesystem and may be recoverable after it is freed.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `sdk-embedded-runtime`: ephemeral state may use unnamed files on disk, with an opt-in in-memory mode.
- `machine-images`: preparation holds no redundant copies.

## Impact

- `crates/nestlet-runtime` (`runtime_storage.rs`, `images.rs`, `guest_oci.rs`, `system_disks.rs`, `lifecycle.rs`), `crates/nestlet-vmm` disk creation and launch.
- The native ABI gains a storage mode, so its version changes. `crates/nestlet-ffi`, `crates/nestlet-node` and both SDKs follow it.
- No protobuf change. Explicit external hosts and their stores keep their format.
- Needs a host and engine release, then a minor SDK release.
