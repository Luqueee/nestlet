# Tasks

## 1. Feasibility and contract

- [x] 1.1 Test the pinned virtiofsd candidate, engine build, licensing, sandbox modes and non-root serving on supported hosts; document evidence. Fail closed if owner-bounded access cannot be enforced.
- [x] 1.2 Design secure path resolution and pinned identity under the peer uid and supplementary groups, including symlinks, path replacement, permission changes and restart.
- [x] 1.3 Define and regenerate the breaking gRPC contract for directory registration, mount access and explicit snapshot/fork modes; migrate all clients, error mappings and documentation.
- [x] 1.4 Determine host-managed independent-copy placement, ownership, lifecycle, persistence and recovery without ever deleting caller directories.

## 2. Host and backend

- [x] 2.1 Replace image-volume state and size/quota behavior with per-owner directory registrations; create unique owner-accessible managed directories when no path is supplied, report their paths, and refuse legacy image registries without modifying their data.
- [x] 2.2 Enforce owner-bounded access and read-only mounts across the registration, start, serving and recovery lifecycle; reject unsafe paths and unsupported serving modes.
- [x] 2.3 Support concurrent directory mounts and explicit in-use removal without deleting caller data.
- [x] 2.4 Add QEMU virtio-fs transport, automatic cache policy and per-mount daemon lifecycle; reject unsupported backends and missing prerequisites.
- [x] 2.5 Implement explicit shared and independent-copy checkpoint/fork modes, per-restore and per-child independence, lifecycle accounting and crash-safe cleanup.

## 3. Guest, CLI and SDKs

- [x] 3.1 Enable built-in guest kernel virtio-fs support, implement tag mounting and produce verified versioned guest assets.
- [x] 3.2 Pin, build and package virtiofsd and required license/source material in the engine; validate empty PATH and missing assets.
- [x] 3.3 Implement `nestlet volume create NAME [--path DIR]`, read-only mounts, configurable guest-visible owner UID/GID (default 0:0) and explicit checkpoint choices; cleanly remove size-based behavior.
- [x] 3.4 Implement equivalent operations in Go and TypeScript, preserve remote host-path semantics, and remove old image-volume APIs and tests.
- [x] 3.5 Update user/operator docs: breaking upgrade and recovery, live sharing versus independent copies, non-atomic copy consistency, auto-cache behavior and security limitations.

## 4. Verification

- [x] 4.1 Add focused tests for managed and supplied directories, path reporting, non-destructive removal and name reuse, simultaneous mounts, access and guest-owner modes, non-root guest file creation and reopening, invalid paths, replacement races, access denial, lifecycle failures and legacy data preservation.
- [x] 4.2 Keep system-host ProtectHome; use isolated per-owner systemd services for path validation, copying and virtiofsd, with cleanup on failure and shutdown and fail-closed behavior without the required sandbox.
- [x] 4.3 Cover both checkpoint modes, repeated restores, independent fork children, failures and cleanup; exercise host and guest writes and read-only denial.
- [x] 4.4 Run contract generation and fake-host conformance for both SDKs; run real QEMU and both-node rig tests including daemon absence, crashes and recovery.
- [x] 4.5 On a system host with distinct users and root, test path permissions, group permissions, symlink escapes, rename/replacement and changed permissions, read-only writes, restart and configured sandbox.
- [x] 4.6 Validate OpenSpec and applicable project checks; report missing platforms, unverified behaviors, engine licensing and security limitations.
