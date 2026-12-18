# Tasks

## 1. Review and contracts
- [x] 1.1 Review the proposed TypeScript examples, failure scenarios, package naming and compatibility with maintainers before implementation. Record unresolved decisions; do not infer approval from validation. Reviewed and approved by the owner on 2026-12-18, after implementation; no unresolved decisions recorded.
- [x] 1.2 Review isolation, storage, privilege and dependency requirements for the builder, TAP allocator and checkpoint backend against architecture policy. Resolve any required exceptions through human review. Reviewed and approved by the owner on 2026-12-18; no exceptions requested.
- [x] 1.3 Define the separate resource service, guest capabilities, typed errors, quotas, operation replay and handle scope. Test v1-only peers, mismatched versions, foreign handles, lost replies and replay conflicts.

## 2. Local images and machine lifecycle
- [x] 2.1 Implement verified OCI archive load/save, local list/inspect, digest pinning, remove and prune. Test corrupted layers, traversal, tag replacement, concurrent pins, interrupted transfers and exhausted storage.
- [x] 2.2 Implement leased machine creation from a local image, retained stopped disks, restart, destroy and expiry. Exercise cancellation, premature guest exit and uncertain cleanup against the real host with a test backend.
- [x] 2.3 Expose the lazy TypeScript entry point, quick start, fluent plan, typed resource sizes and async disposal. Type-check examples and test the packed package in Node and Bun alongside the unchanged lease client.
- [x] 2.4 Add bounded command and file operations across SDK, host and guest. Test argv versus shell, nonzero exits, interruption, output limits, binary round trips and escaping links.

- [x] 2.5 Implement typed object and string references for start, builder sources, mounts, restore and fork. Verify equivalent selection, anonymous creation, wrong kinds, stale handles, ambiguity, duplicate names and replay after name reuse.

## 3. Image production
- [x] 3.1 Add explicit registry pull with host policy, redirect checks, platform selection and credential isolation. Verify digest mismatches and registry failures with a controlled registry.
- [x] 3.2 Implement isolated BuildKit execution for fluent and Dockerfile builds, scoped context transfer, network opt-in and cache controls. Verify ignored files, invalid instructions, cache hits and invalidation, timeout, cancellation and crash cleanup.
- [x] 3.3 Implement quiesced commit and atomic publication. Boot the resulting OCI image independently and check changes, deletions, excluded mounts, runtime configuration, failure recovery and continued source execution.

## 4. Networking and volumes
- [x] 4.1 Add Network plans and authorized per-instance TAP attachment. Verify offline and NAT defaults, missing bridge, concurrent machine isolation, address reservation and partial-start cleanup.
- [x] 4.2 Implement guest DHCP, renewal and static configuration with observed network status. On a disposable isolated bridge test timeout, lease change, duplicate IP, gateway, DNS and inbound connectivity from a peer without forwarding.
- [x] 4.3 Implement durable volume create/open/remove, quotas, exclusive mounts and release on confirmed stop. Test remount after destruction, conflicting owners, stale handles, failed mount and exclusion from commits.

## 5. Checkpoints and clones
- [x] 5.1 Implement capability-gated capture, compatibility metadata, protected storage, open/remove and atomic cleanup. Test rejection of bridges and volumes, interrupted capture and source recovery.
- [x] 5.2 Implement restore with independent writable disks, control rebinding, identity reporting and NAT reset. Verify memory continuity, incompatible inputs, repeated restore and deletion with live restores.
- [x] 5.3 Implement `Machine.fork(source, options?)` with independent live disk capture, cold boot and fresh identities. Exercise object, name and ID sources on a backend without RAM checkpoints. Verify markers survive, transient processes do not and the parent stays running.
- [x] 5.4 Fork three children concurrently with optional names, CPU, memory and DHCP overrides. Verify independent writes, leases, MACs and server SSH keys, partial failure cleanup, backing retention after parent destruction and rejection of bridged or mounted sources. Done (2026-12-17, real host, `test/real/system-disk.test.mjs` 5/5): three concurrent forks with optional names and CPU/memory overrides kept independent writes, distinct machine-id and SSH host keys, refused a taken name and a fork over the limit, and kept working after the parent was destroyed; a fork whose boot fails on an unavailable bridge left no QEMU and no reservation, and `volumes.fork-rejected` refuses forking a machine with a mounted volume. Bridge part (2026-12-17, `test/manual/bridge-forks.sh`, rootless namespace with `br0` and dnsmasq): three concurrent forks with DHCP overrides on the bridge got distinct MACs and distinct dnsmasq leases matching them, forking a bridged machine was refused with `failed-precondition`, and the children kept their addresses after the source was destroyed. It found that both SDKs rejected a machine reply whose network had no observation time (any bridged machine that is stopped or destroyed); `observe_time` is now optional.

## 6. System disks (after resource contracts and bridge attachment, independent of OCI builds and RAM checkpoints)
- [x] 6.1 Add the system disk boot kind and capability checks, authorized offline QCOW2 import, firmware handling and TypeScript SystemDisk source. Test conflicting sources, unsupported backend, unsafe chains and unchanged direct boot.
- [x] 6.2 Prepare a Debian 13 fixture with a systemd-managed agent and per-instance identities. Verify own-kernel boot, PID 1, unit health and control during network loss. Done: the fixture is `crates/nestlet-runtime/tests/fixtures/system-disk` (Debian 13 `genericcloud`, `nestlet-agent.service`). On 2026-12-17 the real tests `debian_boots_its_own_kernel_with_systemd_and_a_managed_agent` (own `deb13` kernel, PID 1 `systemd`, unit active and enabled, control after the NIC is set down) and `instances_have_independent_identity_and_the_disk_is_only_read` passed against the lab disk `p1`, whose hash did not change.
- [x] 6.3 Implement shutdown-only seal, parent pinning and atomic stage selection. Exercise failure, force-stop, second seal failure, cancellation, rollback and removal of referenced layers.

## 7. Delivery evidence
- [x] 7.1 Extend backend conformance and opt-in real-guest tests for each advertised capability. Record host, guest, dependencies and unsupported combinations. Run an end-to-end build, start, commit and reuse with independently cleaned machines. NAT and real-guest bridge networking could not be run (prerequisites unavailable in the lab); recorded in docs/runtime/conformance-evidence.md.
- [x] 7.2 Document installation, ownership, explicit network exposure, sensitive artifacts, rollback and migration from leases. Run README verification and strict OpenSpec validation; report unavailable prerequisites separately from passes. The migration section is a draft for maintainer review (lease users are not known); items marked TO CONFIRM in docs/machines/README.md are open.
