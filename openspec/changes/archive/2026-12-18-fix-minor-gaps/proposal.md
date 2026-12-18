## Why

The clean-machine smoke of Nestlet found three minor gaps; the owner asked for these fixes on 2026-12-18.

- The prepared-disk cache is published read-only (directories `0555`), so `rm -rf ~/.local/state/nestlet` fails without `chmod -R u+w`.
- `nestlet ps` shows the image digest, not the image the user named.
- The user service stops at logout; setup only hints at `loginctl enable-linger`.

## What Changes

- New cache entry directories are `0700` (owner-private, removable); files stay `0444` and every verification stays. Reuse accepts `0555` (entries of earlier versions) and `0700`.
- `Machine` gains `image_reference` (field 14, additive, internal to the SDKs): the reference the machine was started from. `nestlet ps` shows it in the IMAGE column, else the short digest (`sha256:` and 12 hex digits). Columns stay tab-separated.
- `nestlet setup --linger` runs `loginctl enable-linger` for the current user, without sudo; if it is refused, setup reports the error and the manual command and exits nonzero. Without the flag the hint stays (now naming the flag).

## Capabilities

- Modified: `oci-workspaces` (Immutable shared cache publication, Verified cache reuse), `workspace-cli` (Active VM inventory), `host-installation` (One-command setup).

## Impact

`guest_oci/cache.rs`, `host_grpc/machines.rs`, `cli.rs`, `cli/setup.rs`, `cli/args.rs`, `machine.proto` and its generated Go code, README and `docs/runtime`.
