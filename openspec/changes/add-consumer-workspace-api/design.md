## Context

See `proposal.md` for motivation. Today a consumer composes `prepare_cached_guest_oci(WorkspaceConfig, GuestOciPreparation)`, then `Workspace::start_with_workspace_disk`, `enable_control`, `spawn_workspace` with `WorkspaceProcessRequest` and `LogMode::Callbacks`, then `Process::wait`. The five asset paths are split across two structs under different names (`base_image` is the boot disk, `output_base` is a blank ext4 qcow2). The lower-level error types carry retained resources and must not be flattened. Nestlet is Linux x86-64/QEMU only and the runtime API is synchronous and unstable.

## Goals / Non-Goals

**Goals:**
- One short path from layout to captured output, with safe, documented defaults.
- Reuse the existing cache, lifecycle and process code; add no second implementation.

**Non-Goals:**
- Starting the image's ENTRYPOINT/CMD automatically, long-running service management, streaming APIs beyond the existing callbacks, async APIs, registries, non-Linux hosts, cache eviction.
- Replacing or deprecating the building-block API.

## Decisions

1. **Placement: a module in `nestlet-runtime`, no new package.** `architecture-policy.json` registers packages, not modules, and the layer only composes sibling modules. Alternative: a new `nestlet` facade crate. That would be a new package and public boundary that needs maintainer registration and buys nothing until a second runtime exists. Re-export from `lib.rs` only the items below.
2. **Shape (names for maintainer approval):** `Host` built by `Host::new(HostAssets)`; `Host::prepare(&Path) -> Result<PreparedImage, GuestOciError>`; `Host::start(&PreparedImage) -> Result<Workspace, StartError>` returning the existing, already control-enabled `Workspace`; `Workspace::run(&self, argv, RunOptions) -> Result<Output, RunError>`. Only `Host`, `HostAssets`, `PreparedImage`, `StartOptions`, `RunOptions`, `Output` and `RunError` are new. `Workspace` is reused instead of introducing a handle that wraps it.
3. **`HostAssets`** holds five required paths (kernel, initramfs, boot image, blank ext4 image, cache directory) and optional overrides for `qemu`, `qemu-img` and `mkfs.ext4`, which otherwise resolve from `PATH`. The cache directory has no default: it must be private and on the filesystem of the temporary directory, so choosing one is the caller's decision. All other settings use the lower layer's defaults; callers needing different limits, timeouts or networks use the building blocks or `Host::start_with`.
4. **Networking and proxy:** `Host::start` is offline (as `WorkspaceConfig::network = None`). `Host::start_with(&PreparedImage, StartOptions { network, proxy })` accepts the existing types, so the short path does not duplicate them.
5. **Default command as data:** `PreparedImage::default_argv() -> Option<Vec<String>>`, computed from the verified configuration (ENTRYPOINT then CMD). It is pure and consistent with the existing requirement that Nestlet never runs the image command itself. Alternative: `run_default()`. Rejected: it would start the image command implicitly and change `oci-workspaces` semantics.
6. **`run` bounds:** `RunOptions { timeout (5 min), max_output_bytes (16 MiB per stream), cwd, env, user, use_proxy }`, with defaults via `Default`. It uses `spawn_workspace` with `LogMode::Callbacks` and a shared counter; the sinks return an error over the limit, which the existing contract turns into a stop request and an output failure.
7. **Errors:** no umbrella enum. Preparation and start keep `GuestOciError` and `StartError`. `RunError` variants: `Spawn(io::Error)`, `OutputLimit`, `Timeout { terminated: bool }`, `OutputFailure(String)`, `Uncertain(String)`. Exit status is only returned on `ProcessOutcome::Exited`.
8. **Timeout mechanics:** `Process::wait` blocks without a deadline and consumes the handle, so a crate-private `Process::wait_deadline(&mut self, timeout)` waits on the existing result channel with `recv_timeout` and keeps the handle; on expiry `run` calls `Process::stop` and reports whether it confirmed termination. No helper thread is needed.
9. **Additive, no cutover:** nothing is removed. The existing real-QEMU tests keep using the building blocks; one new test covers the whole path.

## Risks / Trade-offs

- [The facade hides knobs, and callers outgrow it] → every default is the lower layer's, and the building blocks stay public; the README states when to drop down.
- [Output cap applies per stream, not per process] → documented; total memory is bounded by twice the cap.
- [Timeout thread cannot cancel a blocked sink] → document that a slow sink can delay `run`, as `Process::wait` already states.
- [New public names become hard to change] → the crate API is declared unstable; names stay pending maintainer approval before implementation.
- [No security claim] → documentation repeats that this is not a sandbox.

## Migration Plan

Additive. No migration. Rollback is removing the module and its re-exports.
