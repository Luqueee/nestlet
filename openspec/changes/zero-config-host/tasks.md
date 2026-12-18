# Tasks

## 0. Review
- [ ] 0.1 Owner review of proposal, design and spec deltas; decide the open questions in design.md (asset publishing pipeline, `default_image`/`default_shell` removal, SDK Go entry-point name, idle shutdown, pull progress). Decided by the owner on 2026-12-18: asset pipeline = GitHub Actions job in this repo; Go entry point `nestlet.Connect(ctx)`; no idle shutdown; no pull progress in the first version (the host logs the pull). `default_image`/`default_shell` removal still open.

## 1. Host defaults and optional config
- [x] 1.1 Make `Config` fields optional with defaults per the design table; absent file means defaults (`nestlet-host` with no argument, `NESTLET_CONFIG`, then `$XDG_CONFIG_HOME/nestlet/host.json`); keep strict validation of a present file. Done in `host_grpc.rs` (`Config::open`/`locate`): argument, `NESTLET_CONFIG`, `$XDG_CONFIG_HOME/nestlet/host.json`, else defaults; every field optional; unknown fields still rejected.
- [x] 1.2 Flatten `system` into the top level; always construct the machine service; default store/cache under `$XDG_STATE_HOME/nestlet/`. Done: `system` flattened into `Config`; machine service always built (a VZ host keeps `Service::unconfigured`); `store`/`cache_dir` default to `$XDG_STATE_HOME/nestlet/{store,cache}`, created `0700`; the default socket directory is created `0700`.
- [x] 1.3 Reject removed fields (`assets`, `images`, `default_image`, `default_shell`, `system`, `socket` under activation/managed is ignored) with errors naming the replacement; default backend QEMU (`vm-backends`). Done for `assets`, `images` and `system` (errors name the replacement) and the QEMU default. `default_image`/`default_shell` stay accepted for now because the CLI still reads them (7.x, next PR). `socket` is ignored under `--managed`; under socket activation it is ignored once 1.5 lands.
- [x] 1.4 Resolve guest assets from the standard locations for the host's version; discover OVMF from known paths with the `firmware` override; error naming `nestlet setup`. Done in `install.rs`: `kernel`, `initramfs.cpio.gz`, `boot.qcow2`, `blank.qcow2` in `$XDG_DATA_HOME/nestlet/guest/<version>/` then `<binary dir>/../share/nestlet/guest/<version>/`; OVMF search list; errors name `nestlet setup` and the paths searched. `nestlet-host --version` prints the version for harnesses. No KVM check at host start (a CI fake host has none); `nestlet setup` 3.3 checks `/dev/kvm`.
- [ ] 1.5 Socket activation: adopt `LISTEN_FDS` fd 3 (checks per spec), keep the peer-uid filter, refuse a foreground bind over a systemd-held socket; standard socket default.
- [x] 1.6 `--managed` host uses the same defaults and optional config; no SDK-written profile. Done: the supervisor writes `{socket}` plus the optional profile (`locate_host_config`), no profile needed; the lifetime-pipe protocol is unchanged.
- [x] 1.7 Verify whether the old `system.store` layout is the machine store (design Migration inference); document `store` override. Finding: the old `system.store` layout IS the machine store (`SystemDiskStore::open` root is what `Service`, `VolumeStore` and `ImageCatalog` receive; nothing else lived elsewhere). Keeping `store` pointed at it needs no data migration. Recorded in `docs/machines/README.md`.

## 2. Auto-pull and image source
- [x] 2.1 Default registry policy `docker.io` anonymous; `registries` replaces it, empty list turns pulling off. Default `docker.io` policy via `RegistryPolicy::docker_hub()` when `registries` is absent; docs updated.
- [x] 2.2 Docker-style reference normalization at lookup, pull and pinning. One short-form catalog name (`alpine:latest`) in `normalize_tag`/`Reference::tag_name`; `name@digest` resolves by digest; old keys normalized on read.
- [x] 2.3 Pull missing reference on machine start with shared single-flight pulls, existing bounds, error surfaces the registry reason (rate limits); decide pull progress/timeouts. `CreateMachine` calls `Inner::ensure_image` (per-reference async lock, recheck, then the same `fetch` as `PullImage`); the host logs pull start and end.
- [x] 2.4 Remove `images` map, `with_configured_images`, `validate_host` image check and the configured-image path; reject then reserve `configured_image_id` (field 13) in the proto; regenerate Go and TS clients; enforce one machine source. Host `Config` fails an `images` key with ``removed field `images`: use the image catalog ...``; `CreateMachine` requires exactly one of `disk_id` and `image`; field 13 and the name are `reserved`; `nestlet run <ref>` sends `image` (host pulls), bare `run` uses `default_image` the same way (the CLI reads the default command with `InspectImage`); SDKs lose `images`/`configuredImage`.
- [x] 2.5 Tests: normalization table, cached vs missing, refused pull leaves no machine/catalog entry, concurrent first starts, digest mismatch. Rust unit tests: `host_grpc_autopull.rs`, `images.rs` normalization; no conformance scenario (no registry fixture reachable from fake or real hosts).

## 3. `nestlet setup` and units
- [ ] 3.1 Pinned asset manifest (names, sizes, SHA-256, version) generated at build time and embedded.
- [ ] 3.2 Download, verify, extract to temporary dir, atomic rename; idempotent; clean on mismatch.
- [ ] 3.3 `/dev/kvm`, OVMF and `qemu` checks with remedies; linger hint.
- [ ] 3.4 `nestlet.socket` (`ListenStream=%t/nestlet/host.sock`, `DirectoryMode=0700`, `SocketMode=0600`) and `nestlet.service` units with absolute `ExecStart`; install, `daemon-reload`, `enable --now nestlet.socket`.
- [ ] 3.5 Test units with `systemd-analyze --user verify` and an activation test on a real user manager.

## 4. Asset release pipeline
- [ ] 4.1 Decide the owner of the pipeline (design open question 1).
- [ ] 4.2 CI job builds the guest assets reproducibly from `crates/nestlet-runtime/tests/fixtures/control`, publishes them with their SHA-256 list as release artifacts.
- [ ] 4.3 Two-stage build: digests exist before the binary is built; check that the embedded digests equal the published ones before release.

## 5. TypeScript SDK
- [x] 5.1 `createNestletClient()` with no arguments: explicit `socketPath`, then standard socket, then private `nestlet-host --managed` from `PATH`; typed error naming `nestlet setup`. Done: `createNestletClient()` resolves `socketPath`, then `$XDG_RUNTIME_DIR/nestlet/host.sock` (connect probe), then `nestlet-host --managed`; `HostSetupError` names `nestlet setup`. The KVM case is reported only if the host says so at startup.
- [x] 5.2 Remove the `host: { executable, assets, backend, images, system }` option and config writing (`host/config.ts`, `startup.ts`); runtime rejection of the former option. Done: `host/config.ts`, `launch.ts`, `lifecycle.ts`, `registries.ts`, `startup.ts`, `model/system.ts` removed; passing `host` throws a `TypeError`.
- [x] 5.3 Update unit/types/conformance tests, README; minor version bump (0.x). Done: unit tests (`host.test.mjs`), architecture map, real-test support, README "Breaking changes in 0.4.0"; `nestlet` and `@nestlet/client` 0.4.0.

## 6. Go SDK
- [x] 6.1 Add the zero-argument connect/launch entry (name decided in 0.1), same resolution as TS; keep `Dial`. Done: `nestlet.Connect(ctx)` (standard socket, else the managed private host); `*SetupError` for the missing host/assets; `Dial` kept.
- [x] 6.2 Remove asset fields from `HostConfig`/`Launch`; update tests, conformance and README. Done: `Launch`, `HostConfig`, `HostAssets` and `HostBackend` removed (nothing is left to pass); tests, conformance harness and README updated.

## 7. CLI
- [ ] 7.1 Standard socket, `--host`/`NESTLET_HOST`; stop reading `host.json`/`NESTLET_CONFIG`; keep the socket privacy checks.
- [ ] 7.2 Bare `nestlet run` uses `alpine` and `/bin/sh`; missing image pulled by the host.
- [ ] 7.3 Add `nestlet setup`; error messages naming `nestlet setup` and the foreground host.
- [ ] 7.4 Usage text; `ps` wording.

## 8. Docs
- [ ] 8.1 README "Run a command": `nestlet setup` then `nestlet run`.
- [ ] 8.2 `docs/runtime/README.md` config reference, socket activation, standard paths, `docs/machines/README.md` installation/configuration table and Rollback. Config reference, standard paths, installation table, migration and rollback of the host config are done (PR 3); socket activation and the unit rollback stay for 1.5/3.x.
- [ ] 8.3 State the Docker Hub default and its tradeoff, and how to restrict it.
- [x] 8.4 Migration notes for existing `host.json` files and SDK callers. `docs/machines/README.md` "Zero-config host: migration and rollback", TypeScript README "Breaking changes in 0.4.0", Go README.

## 9. Conformance and rig
- [x] 9.1 `nestlet-rig`, `fault_host.rs`, `lan-lab.mjs`, `real_cli.rs`, `real_qemu.rs`, `host_grpc.rs` tests: stop writing `assets`/`images`/`system`; lay assets out as an install directory and set `XDG_DATA_HOME` (no asset-path option). Done: `real_cli.rs` spawns through `launch_with`, so it follows `real_qemu.rs`; `fault_host.rs` (default-host refusal), `lan-lab.mjs`, `real_qemu.rs`, `host_grpc.rs`, TS real tests (`real-support.mjs`, `tinfra.config.ts`, `managed.test.mjs`), TS/Go conformance harnesses write the flat config and set `XDG_DATA_HOME`.
- [x] 9.2 Replace tests that preload a local OCI layout with load into the catalog or a local test registry. Done for the `images` map: real Rust tests load the fixture layouts with `LoadImage` (`load_fixtures`); conformance `machines.image-runs-with-its-defaults` loads `oci_archive` (replaces `configured-image-runs-with-its-defaults`); `machines.configured-image-is-pinned-...` deleted (covered by `images.remove-in-use`). `NESTLET_IMAGE_DIR` is gone.
- [x] 9.3 `rig-guest-preparation`: output the install layout. Done: `prepared.env` exports `XDG_DATA_HOME` for `<cache>/data/nestlet/guest/<version>/`; the lab provides `XDG_DATA_HOME` as its baseline install; identity format `prepared-guest-v3` (the first run re-prepares); `NESTLET_CACHE_DIR` stays separate.

## 10. Verification
- [ ] 10.1 `openspec validate --all --strict`, `cargo test --locked`, TS and Go unit and conformance suites.
- [ ] 10.2 Clean-machine smoke: fresh user, `nestlet setup`, `nestlet run -it alpine /bin/sh` with no other steps; second run uses the cache; second terminal `nestlet ps` sees it.
- [ ] 10.3 SDK smoke with no daemon (private host) and with the daemon (shared host); missing install gives the typed error.
- [ ] 10.4 Negative checks: digest mismatch in setup, `registries: []`, old `host.json` errors.
