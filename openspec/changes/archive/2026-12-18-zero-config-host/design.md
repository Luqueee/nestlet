# Design

## Context

Three layers decide how a user reaches a machine today: the host process and its `host.json`, the CLI (which reads the same `host.json` to find the socket and `default_image`), and the SDKs (which write a private `host.json` from `host: { executable, assets, backend, images, system }`). The three must agree on asset paths and image IDs. Nothing in `host.json` is something a Docker user would expect to type.

Current code facts this design builds on:

- `Config` in `host_grpc.rs` has required `socket`, `assets`, `backend` and a non-empty `images` map (`validate_host`); machines exist only when `system` is present; `registries` empty means pulling off. `deny_unknown_fields` everywhere.
- `bind()` requires the socket directory to be owned by the user with mode 0700 and chmods the socket to 0600. The peer-uid filter (`only_host_user`) runs on every accepted connection.
- The host has no `LISTEN_FDS` support. The CLI checks directory 0700 and socket 0600 before connecting.
- `nestlet-host --managed` is the private-host supervisor the SDKs use; it reads a profile (`NESTLET_CONFIG`/`host.json`).

## Decisions

### 1. A systemd user daemon with socket activation

`nestlet-host` runs as a systemd user service (no root; the user needs access to `/dev/kvm`). `nestlet.socket` listens on `$XDG_RUNTIME_DIR/nestlet/host.sock` (`DirectoryMode=0700`, `SocketMode=0600`) and starts `nestlet.service` on the first connection. Nobody starts a second terminal.

Flow:

1. `nestlet setup` installs `nestlet.socket` and `nestlet.service` in `$XDG_CONFIG_HOME/systemd/user/` and runs `systemctl --user enable --now nestlet.socket`.
2. A client (CLI or SDK) connects to the standard path. systemd already holds the listening socket, so the connect succeeds and queues.
3. systemd starts `nestlet.service`; the host finds `LISTEN_PID == getpid()` and `LISTEN_FDS == 1`, adopts fd 3 as its listener (checking it is a Unix stream socket) and serves. The peer-uid check still applies per connection. The mode checks in `bind()` apply only to a socket the host binds itself.
4. The service keeps running until stopped (no idle exit): machines die with their host, so an idle timer could kill nothing useful but would also race new starts. Revisit if memory use of an idle host matters.

The CLI never spawns a host. "Commands never start a host implicitly" becomes "the CLI never spawns one; systemd may activate one". `nestlet ps` therefore can start the daemon; accepted, it is idle and cheap.

Foreground `nestlet-host` (explicit socket path or the standard path, optional config path argument) stays for debugging and non-systemd systems. If the standard socket is already systemd-held, a foreground host refuses to bind over it and says so.

Lifetime: user services stop at last logout unless lingering is enabled. `nestlet setup` reports `loginctl enable-linger` as a hint and does not run it.

Why not CLI-spawned: it would make the CLI own a long-lived process and its logs, and two clients racing would need a lock. Socket activation gives that for free.

### 2. `nestlet setup`

One command, idempotent, no root:

1. Check platform (Linux x64) and `/dev/kvm` read/write access; on failure name the cause (missing device, not in group `kvm`).
2. Find OVMF firmware code and vars template in known paths (`/usr/share/edk2/x64`, `/usr/share/OVMF`, `/usr/share/edk2-ovmf`, `/usr/share/qemu`, …); report which it found or the packages to install.
3. Download the guest assets for this binary's version, check size and SHA-256 against digests compiled into the binary, extract to a temporary directory next to the target and rename atomically into `<install>/guest/<version>/`. A mismatch removes the temporary directory and installs nothing.
4. Install and enable the user units (absolute `ExecStart` of the `nestlet-host` found next to the CLI, else on `PATH`).
5. Print what was done and what is still missing (QEMU not on `PATH`, lingering).

The assets (kernel, initramfs with agent, boot image, blank disk; about 18 MB) are today built reproducibly from `crates/nestlet-runtime/tests/fixtures/control`. Setup downloads them from the Nestlet repository's release artifacts for the same version; the SHA-256 values are pinned in the binary so the download location is not trusted. **Decision recorded:** pinned in the binary, not fetched with a manifest, so a compromised release page cannot change what a given binary accepts. The pin is `crates/nestlet-runtime/guest-assets.json` (version, `base_url` template `https://github.com/Luqueee/nestlet/releases/download/v{version}/`, per file name, size, SHA-256) embedded at build time; until the release pipeline publishes assets (task 4) its values are placeholders, and `nestlet setup` without `--assets` then fails with `no published guest assets for version X; use --assets DIR` instead of downloading. Who builds and publishes the artifacts in CI is an open question (below).

No other component names guest asset paths: not CLI flags, not SDK options, not `host.json`. The host resolves assets only from the install location for its own version.

### 3. One image source with auto-pull; Docker Hub allowed by default

The host `images` map and `configured_image_id` go away. Only the machine catalog (verified, digest-pinned entries) remains. Starting a machine from an image reference that is not in the catalog pulls it first, with the existing digest and layer verification, bounded by `max_archive_bytes`. A reference already present is used as is (no refresh, like `docker run`); `pull` refreshes. `loadImage` and builds are unchanged and still populate the same catalog.

References normalize like Docker: `alpine` → `docker.io/library/alpine:latest`, `user/app` → `docker.io/user/app:latest`, a first component with a dot or colon or `localhost` is a registry host, digests are kept. The platform pulled is the guest's (`amd64` on the QEMU Linux x86-64 guest).

The catalog stores and lists a tag in Docker's short form: `docker.io/` and the `library/` namespace of a single-component Docker Hub name are dropped (`docker.io/library/alpine:latest` → `alpine:latest`, `docker.io/acme/app:1.2` → `acme/app:1.2`), other registries keep their host (`ghcr.io/acme/app:1`). Lookup, pull, load, tag, build and commit normalize to that one form before touching the catalog, so every spelling of a name finds the same tag and local tags such as `fixture:1` are unchanged. A catalog written with qualified pulled tags is normalized as it is read. The spec's resolved form (`docker.io/library/alpine:latest`) is the pull's registry address; the short form is its catalog name.

Default registry policy: `docker.io` (anonymous). `registries` in the optional config **replaces** the default list: listing registries adds them and drops Docker Hub unless it is listed too; an empty list turns pulling off.

**Security tradeoff.** The previous default (pulling off unless an operator listed a registry) meant nothing reached the network without an explicit decision. The new default lets any process of the host's user cause the host to download and run public images. Consequences:

- Supply chain: mutable tags and typosquatted names. Mitigated, not removed: content is digest-verified against the registry's manifest, layer extraction rejects unsafe paths and links, images run in a microVM with a disconnected network by default, and downloads are size-bounded.
- Egress: the host (not the guest) contacts Docker Hub; a shared host's operator may not want that. Mitigation: `registries: []` or a narrower list.
- Availability: anonymous Docker Hub pulls are rate limited per IP, so a first run can fail with a registry error; the error must surface the registry's reason.
- Disk: pulls fill the state directory; existing archive and catalog bounds apply.
- Same-user model is unchanged: processes of the same user are already not distinguished (see `host-socket-access`). The default only matters because it removes a prompt-free brake, not because it adds a new principal.

### 4. Optional `host.json`, for the operator of a shared host

The file is read only by the host: path argument, else `NESTLET_CONFIG`, else `$XDG_CONFIG_HOME/nestlet/host.json`. Absent means all defaults. A present file is validated strictly (unknown fields rejected).

| Field | Default |
| --- | --- |
| `socket` | `$XDG_RUNTIME_DIR/nestlet/host.sock`; ignored when systemd passes a socket or under `--managed` |
| `backend` | QEMU, tools from `PATH` (`qemu`, `qemu_img` overrides remain) |
| `firmware` | OVMF found in known distro paths; `{ code, vars_template }` override stays for unusual layouts |
| `store`, cache | `$XDG_STATE_HOME/nestlet/` (`$HOME/.local/state` fallback) |
| `bridges`, `default_bridge` | none |
| `nat` | `false` (guests disconnected unless `--network`/opt-in and the operator enables it) |
| `max_machines` | 4 |
| `max_volume_bytes`, `volume_quota_bytes`, `max_archive_bytes` | existing limit defaults |
| `registries` | Docker Hub |
| `build` | absent (host does not build) |
| `lease_ms`, `foreground_guest_statistics`, `mkfs_ext4` | existing defaults |

Removed: `assets` (resolved from the install location), `images`, `default_image`, `default_shell`, and the `system` wrapper: its fields move to the top level and machines are always on. A file that still has `assets`, `images`, `default_*` or `system` fails with an error naming the replacement; nothing is silently reinterpreted (same approach as `vm-backends` for the former tool keys).

**`default_image`/`default_shell` decision:** they were host fields only because the CLI read the host file. They go away. Bare `nestlet run` uses `alpine` and `/bin/sh`, constants of the CLI. Someone who wants Bash runs `nestlet run -it debian /bin/bash`. The CLI gains no config file in this change; adding one later is an independent decision.

### 5. SDKs: one call, no configuration

`createNestletClient()` (TS) and the Go equivalent (`Connect(ctx)` next to `Dial` and `Launch`; name to be fixed in review) resolve in order:

1. Explicit `socketPath` (unchanged): connect there, never launch.
2. The standard socket: if connecting succeeds (daemon running or socket activation answers), use it as a borrowed host (existing "borrowed host" semantics: closing destroys only owned machines).
3. Otherwise launch a private host with the same defaults: `nestlet-host --managed` found on `PATH`, using the installed assets and the optional host config like any host.
4. If `nestlet-host` is not on `PATH`, or assets for its version are not installed, or `/dev/kvm` is not usable: a typed error whose message names `nestlet setup`. Nothing is downloaded by the SDK.

Resolution is lazy: creating and closing a client contacts nothing (existing scenario). The `host: { executable, assets, backend, images, system }` option and the Go `HostConfig` asset fields are removed (breaking, SDK minor bump in 0.x). `socketPath` stays. The SDK never reads `host.json` or any CLI file; the private host process does read the optional `host.json`, so operator limits apply uniformly.

A private host shares `$XDG_STATE_HOME/nestlet/` with the daemon; the existing requirements on concurrent hosts sharing one persistent store already cover this.

### Standard paths

| What | Location |
| --- | --- |
| Socket | `$XDG_RUNTIME_DIR/nestlet/host.sock` (dir 0700, socket 0600) |
| Guest assets | `$XDG_DATA_HOME/nestlet/guest/<version>/` (default `~/.local/share`); for system packages `<prefix>/share/nestlet/guest/<version>/` next to the binary |
| State (store, cache, volumes) | `$XDG_STATE_HOME/nestlet/` |
| Optional config | `$XDG_CONFIG_HOME/nestlet/host.json` |
| Units | `$XDG_CONFIG_HOME/systemd/user/nestlet.socket`, `nestlet.service` |

Fixed file names in `guest/<version>/` (`<version>` is the host crate version, printed by `nestlet-host --version`): `kernel`, `initramfs.cpio.gz`, `boot.qcow2`, `blank.qcow2`. A directory is used only when it holds all four. Asset lookup order: user data dir, then `<directory of the binary>/../share/nestlet/guest/<version>/`. Tests and the rig point `XDG_DATA_HOME` at a directory laid out like an install; there is no asset-path option.

## Migration

- `host.json` with only `socket`, `backend` (and optional `lease_ms`, limits) keeps working as operator config once `assets` and `images` are gone; every other existing file fails loudly: `assets` ("run `nestlet setup`"), `images` ("images are pulled or loaded into the catalog"), `system` ("move its fields to the top level"), `default_image`/`default_shell` ("removed; pass the image and command").
- Machine create requests using `configured_image_id` are rejected; the field is reserved in the proto. Images previously served from a local layout are imported once with `loadImage`/`nestlet`-side tooling or pulled.
- Machine catalog and store contents at the old `system.store` path are not moved. An operator keeps `store` in the config to keep using it. [INFERENCE] the old store layout is already the machine store, so no data migration is needed; verify in tasks.
- SDK callers delete their `host` option; `socketPath` callers are untouched.
- CLI users lose nothing but `default_image`/`default_shell` customization and the need for a config file.

## Rollback

The change is reversible per release: older binaries read the old `host.json`; the new units can be removed with `systemctl --user disable --now nestlet.socket` and deleting the unit files; installed assets under `guest/<version>/` are inert. The reserved proto field number is not reused, so an older client still decodes. Data written to the state directory by auto-pull is ordinary catalog content that older hosts read.

## Open questions

1. **Who builds and publishes the guest assets in CI?** Candidate: the release workflow runs the reproducible fixture build, attaches the files and a digest list to the GitHub release, and a later step regenerates the digests compiled into the binary. The digests must exist before the binary is built, so the build is two-stage; needs an owner decision.
2. ~~Offline or air-gapped setup~~ Decided in PR 4: `nestlet setup --assets DIR` installs the four files from a local directory. It verifies them against the pinned digests like a download; while the manifest holds placeholders it accepts the files and reports them `UNVERIFIED` (dev, lab). It is the only way to install before assets are published.
3. ~~Pull progress and timeout~~ Decided by the owner on 2026-12-18: no progress in the first version; the host logs the pull start and end.
4. ~~Idle shutdown of the daemon (see 1).~~ Decided by the owner on 2026-12-18: none.
5. Credentials for private registries via the optional config are not specified here.
6. Out of scope: macOS/VZ (the SDK's private launch no longer selects a backend, so a macOS SDK user must use `socketPath` to a hand-run host until a follow-up), system-wide or multi-user daemon.
