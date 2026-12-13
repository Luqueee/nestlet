# Design

## Context

`nestlet-runtime/src/oci.rs` owns both full OCI verification and the metadata-only path used by `cli.rs`. Its `oci/input.rs` stages bounded copies and `oci/materialize.rs` and `materialize/sink.rs` implement the extractor. `guest_oci.rs` calls those modules around `Workspace::start_inner`, guest execution, disk export, and cache publication. The guest binary `src/bin/nestlet-oci-prepare.rs` depends on the runtime only for the OCI API; it mounts the input and output disks and writes the metadata sidecar consumed by `nestlet-agent/src/workspace.rs`.

`nestlet-runtime/src/control.rs` bootstraps v1, then negotiates v2 again for DNS. `process.rs` uses v1 for guest-root `Start` and `Stop` and negotiates v2 for workspace `Start`; `foreground.rs` negotiates v2 for every `Run`. `nestlet-agent/src/main.rs` serves both services over the same virtio-serial port and converts v1 process events into v2 on the agent side. V1 is live, not a dead compatibility API.

## Goals / Non-Goals

- Make image parsing and materialization a leaf dependency and keep VM resource ownership in the runtime.
- Remove live version dispatch and event conversions without weakening the OCI, lifecycle or process contracts.
- Separate Linux device and syscall code from service and session handling so a later agent port can replace the platform layer with evidence.
- Do not change the host API, add a second backend or image source, implement Darwin, or change the filesystem/cache format, workspace execution rules, deadlines, or security claims.

## Decisions

### D1. Split at the image library, not at the preparation VM

`nestlet-runtime` depends on `nestlet-images`, `nestlet-vmm` and `nestlet-protocol`; `nestlet-agent` depends on `nestlet-protocol`. `nestlet-images` depends on neither the runtime, VMM, protocol, nor agent. Its `nestlet-oci-prepare` binary uses the image library and retains the Linux mount and metadata write adapter. Register only the new library package and the runtime-to-images workspace dependency in `architecture-policy.json`; move dependency declarations with their users and preserve the existing verification and dependency-ban checks.

Move `oci.rs`, `oci/input.rs`, `oci/materialize.rs`, `oci/materialize/sink.rs`, and helper-specific tests together. `nestlet-images` exposes the full verifier, bounded staging, extractor and their types. Expose a separately named metadata-only selector for command defaults: it validates metadata but does not verify layer content, and its result is not a verified image token. Keep `PreparedImage`, `Host`, the catalog, and `guest_oci` orchestration and cache code in the runtime. Moving `guest_oci` wholesale would require the image crate to call the runtime that depends on it. Do not introduce callbacks to hide that cycle or copy the extractor. Migrate Rust callers to the crate that owns each symbol without legacy re-exports.

### D2. Preserve the OCI boundary bytes

The host still supplies the helper one bounded JSON argument holding the existing OCI and materialization limits. Preserve error/limit enforcement, `/dev/vdc` input and `/dev/vdb` output, ext4 mount flags, `rootfs` publication, permission policy, and the exact `nestlet-oci-metadata.json` schema and decimal `nestlet-oci-metadata.size` sidecar. The agent keeps its bounded reader; it should not need the decoder/extractor dependency graph just to read metadata. Keep parse, extraction and cache integrity checks in place. The helper is an explicit guest-root command, not the OCI image's default command.

In `guest_oci/cache.rs`, keep the existing transformation domain, serialized limit bytes, ordered asset digests and cache-record format. A crate move alone does not bump the cache transformation. Rebuilding the initramfs with the v3 agent or moved helper changes an already-hashed input, so it selects a new cache key naturally; do not rename, delete, copy, or repair old entries. No in-place migration of existing qcow2 images.

### D3. One wire and one negotiation

Use one `control_v3.proto`: `Negotiate`, `ConfigureNetwork`, unary-to-stream `Start`, bidi `Run`, and `Stop`. Keep `NESTLET_READY_V1` and `START_GRPC_V1` as the existing transport framing bytes, distinct from the version of the service they precede. This preserves the readiness-only fixture and lets a legacy agent reach the negotiation boundary and reject an absent v3 service. Do not carry compatibility RPCs, probing, retries, or a fallback path.

`Negotiate` returns the exact version, typed OS and architecture, and a typed capability set (`WORKSPACE_ROOT`, `WORKSPACE_PROXY_ENV`, `FOREGROUND`, `GUEST_STATISTICS`, `WORKSPACE_DNS`). The host verifies version and platform against the launched workspace, treats absent/unknown required features as unsupported, and stores the result with the channel in `GuestControl`. Use generated v3 clients/servers instead of repeated RPC paths and private v1/v2 conversions. Delete v1/v2 generation, handlers and consumers together. A missing v3 service is a version/compatibility failure; a guest that never answers is still a bounded control timeout, not proof of a particular version. Managed starts keep the existing primary and owned-cleanup error paths.

### D4. Preserve execution behavior through explicit roots

Use a typed `ProcessRoot` with invalid default (`UNSPECIFIED`), `GUEST`, and `WORKSPACE`. Raw runtime execution and the OCI helper use `GUEST`; preserve their existing argv, cwd, environment and process supervision. Reject workspace-only fields on guest-root requests instead of ignoring them. Workspace execution uses `WORKSPACE` and the existing user/cwd/default/proxy precedence. Foreground `Run` stays workspace-root only in this phase; retain initial and subsequent PTY size, stdin, EOF, backpressure, terminal behavior and confirmed-exit handling. `Start` and `Run` share one event type and process ID namespace; `Stop` uses that namespace. Keep the existing lost-acknowledgement and lost-observation distinctions.

Check capabilities from the negotiated snapshot before issuing feature-dependent operations. `ConfigureNetwork` has only a workspace DNS resolver field in v3; it does not configure the VM NIC, gateway, forwards or routes. Use the backend-declared IPv4 resolver once when required, preserving existing resolver files and the trusted-guest initialization condition. Do not send it for offline starts or the OCI preparation VM. Keep established-session feature rejections separate from acquisition failures: a refused request must not stop unrelated owned processes.

### D5. Localize Linux code without a speculative second implementation

Move virtio-port discovery and `AsyncFd` I/O out of `nestlet-agent/src/main.rs` into `platform/linux` code. A service function accepts the resulting bidirectional stream, handles transport framing, and serves one v3 service. Keep the process registry and event/backpressure logic shared; localize the existing workspace mount/DNS/metadata routines, Linux procfs view and exec observer, credential and mount keeper operations, and PTY/syscall pieces under explicit Linux modules. Preserve `openat2`, tmpfile resolver installation, netlink exec evidence, restricted procfs, process reaping and cleanup semantics rather than replacing them with generic Unix approximations. No public platform trait, mock Darwin implementation, or new build target is needed yet.

## Risks / Trade-offs

- **Host and guest mismatch** → Rebuild the static helper and v3 agent as a deployment unit with the runtime. The control fixture builder pins the agent hash; host smoke also pins the initramfs. Rebuild reproducibly and update those identities and generated protocol comparison together. Retain the old verified fixture only as a negative compatibility input, not as a supported choice for the new host.
- **A refactor changes disk or process behavior** → Move leaf files/tests first without algorithm changes. Compare cache-key and metadata bytes for the same inputs; run the CLI/PTY and process-loss regressions plus real OCI/cache conformance after the wire cutover. The unchanged framing keeps lifecycle-only cases useful but cannot prove v3.
- **Feature drift between host and agent** → Exercise a v3 guest missing each required optional capability and assert no corresponding operation is sent. Observe a wrong platform, legacy service rejection, and timeout separately. Do not advertise guest functionality only inferred from the host backend.

## Migration Plan

Land the image move before the coordinated runtime/protocol/agent cutover. Update the helper build command, pinned fixtures, docs, and all repository callers within the change. To install, drain active workspaces and switch the host and agent/initramfs/helper together. For rollback, restore the previous matching host plus guest assets; keep immutable cache entries from both sets of assets. Existing clients that borrow the host socket see the same host RPC schema. Installation, publication and archiving require separate user authorization.
