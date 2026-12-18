# Proposal

## Why

Today a first run needs a lot of setup that Docker never asks for:

- Two terminals: a `nestlet-host` started by hand in one, the CLI in the other. The CLI documents that commands "never start a host implicitly".
- A `host.json` that names internal guest asset paths (kernel, initramfs, boot image, blank disk, cache dir) and at least one local OCI layout directory under `images`. The `images` map and `configured_image_id` are leftovers of the removed workspace service.
- Pulling is off unless `system.registries` lists a registry, and machines exist only when a `system` section is present.
- The TypeScript and Go SDKs make callers pass `host: { executable, assets, backend, images, system }` with the same asset paths to get a private host. An application has to know how the runtime was built.

The owner decided (2026-12-18) that Nestlet works like Docker with zero configuration, and that SDKs and CLI do not depend on each other's configuration.

## What Changes

- `nestlet-host` becomes a systemd **user** service started on demand by socket activation on `$XDG_RUNTIME_DIR/nestlet/host.sock`. Foreground `nestlet-host` stays for debugging and systems without systemd.
- New `nestlet setup`: downloads and verifies the guest assets (SHA-256 pinned in the binary) into a standard install location, installs the user units, locates OVMF firmware and checks `/dev/kvm`.
- **BREAKING** host `images` map and `configured_image_id` machine source removed; the machine catalog is the only image source. Starting a machine pulls a missing reference into the catalog, verifying digests. Short names normalize like Docker.
- **BREAKING** Docker Hub is permitted by default, like Docker. This reverses "pulling is off unless registries are listed"; `registries` in the optional config replaces the default list (empty list turns pulling off).
- **BREAKING** `host.json` becomes optional and operator-only. Every field has a default. `assets`, `images`, `default_image`, `default_shell` are removed; the `system` section is flattened into the top level (machines are always on). State lives in `$XDG_STATE_HOME/nestlet/`.
- **BREAKING (CLI)** commands connect to the standard socket (or `--host`/`NESTLET_HOST`) and no longer read `host.json`; a systemd-activated host may therefore be started by a command. Bare `nestlet run` uses `alpine` and `/bin/sh`.
- **BREAKING (SDKs)** `createNestletClient()` (TypeScript) and its Go equivalent work with no arguments: shared daemon if present, else a private host with the same defaults. The `host: { executable, assets, backend, images, system }` option and Go `HostConfig` asset fields are removed; `socketPath` stays. SDKs never read the CLI's or host's config files. SDK minor bump (0.x).
- Out of scope: macOS/VZ, a system-wide or multi-user daemon, changing the wire contract beyond retiring `configured_image_id`.

## Capabilities

### New Capabilities

- `host-installation`: setup, the socket-activated user daemon, standard paths and the optional host configuration.

### Modified Capabilities

- `machine-images`: default registry policy, auto-pull on start, Docker-style reference normalization; catalog `pull` wording.
- `machine-workloads`: configured OCI image source removed (single catalog/system-disk source); direct local entry point uses the shared daemon or a private host.
- `workspace-cli`: default image/shell and pulls, host discovery without configuration, inventory and `--network` wording.
- `typescript-workspace-client`: zero-argument client and requirements of a private launch.
- `vm-backends`: backend section optional.

## Impact

`nestlet-runtime` (`host_grpc.rs` config, socket activation, `host.rs` asset resolution, CLI, `--managed` host), `api/nestlet/machines/v1` (reserve `configured_image_id`), TypeScript and Go SDKs, `nestlet-rig` and conformance fixtures (they write `host.json` with asset paths today), CI/release pipeline for guest assets, README and `docs/runtime`, `docs/machines`. Security-sensitive: default outbound image pulls by the host and an on-demand daemon. Existing `host.json` files with `images`, `assets`, `system` or `default_*` stop loading, with an error naming the replacement.
