## Why

Running one OCI image today takes three configuration structs, four calls and a hand-written output collector. `WorkspaceConfig` has nine fields, `GuestOciPreparation` has eight (including a second qcow2, `mkfs.ext4`, and three limit structs), and `Workspace::start_with_workspace_disk`, `enable_control` and `spawn_workspace` must be sequenced correctly by every caller. The real-QEMU tests repeat this sequence for every scenario. Luqu will be the first embedding consumer, and each caller re-deriving the sequence invites the lifecycle mistakes the existing contracts are meant to prevent.

## What Changes

- Add a small additive layer over the existing building blocks: configure host assets once, prepare an image from a local OCI layout (cached), start a control-ready workspace, and run a command to completion with captured output.
- Derive the image's default argv (ENTRYPOINT + CMD) as data so a caller can run it explicitly; Nestlet still never starts it by itself.
- Keep every existing error contract: preparation and start return the existing `GuestOciError` and `StartError` with their retained-resource and `retry_cleanup` semantics. Only the new run-to-completion step introduces an error type.
- Put bounds on what the new layer collects (output bytes, wall-clock deadline) so a convenience call cannot grow memory or block without limit.
- Lead the runtime README with the short path; the building blocks remain documented as the lower layer.
- No **BREAKING** change: no existing item is renamed, removed or re-signatured.

## Capabilities

### New Capabilities

- `workspace-consumer-api`: the short consumer path from a local OCI layout to a command's exit status and captured output, its defaults, bounds and error behavior.

### Modified Capabilities

None. `oci-workspaces` requirements (no automatic image command, explicit execution, cache semantics) are unchanged and are reused as is.

## Impact

- `crates/nestlet-runtime`: new module and re-exports in `lib.rs`; no new package or dependency. The package-level architecture policy needs no change.
- `docs/runtime/README.md`: new lead section; one real-QEMU test exercises the whole path.
- The public surface grows; the maintainer must approve its names and shape (see `design.md`, Decisions 1 and 6).
