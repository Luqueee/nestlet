# Design

## Context

`nestlet-rig run` already builds host-side binaries and syncs them, but `sync.rs` copies the configured lab assets unchanged. The real lab's `p1` disk reported no foreground-process capability; a different disk worked. The configured build disk also carries tools that would be lost if it were replaced with a generic image. Rig sandboxes overlay the lab store, so they cannot publish prepared fixtures back into it.

## Goals / Non-Goals

**Goals:** Use a guest built from the current checkout without editing the input lab, retain both disk roles, and make reuse and failure observable.

**Non-Goals:** Modify a production image; install a consumer runtime; bypass the pinned fixtures of `scripts/real-vm-tests.sh`; or claim workspace parity from machine-only conformance.

## Decisions

1. **Build once before dispatch.** The coordinator builds the portable agent and image-workload helpers from the current source with the locked toolchain. The existing lab remains an explicit input; there are no machine-specific defaults or implicit downloads. A supplied host binary does not disable guest preparation. Verify portability and tool availability before starting units.
2. **Derive each disk, never replace it.** In a rig-owned scratch store, make the configured system and build disks available read-only, boot an isolated writable view of each with the existing machine API, upload the agent to a temporary path and atomically replace it inside the guest, then seal the view. Export a self-contained derived disk with its role and all other contents preserved. Do not write to the configured store. Verify boot, agent identity and role-specific tools before publication. If the original guest cannot safely execute, update or seal, fail with its id and cause; do not silently substitute a generic disk. The preparation VM is bounded by the node budget and timeout and is torn down on all paths.
3. **Prepare the image-workload initramfs separately.** Rebuild the rig-owned initramfs from the configured baseline and current portable agent and helpers, preserving the other input content. Boot and negotiate its capabilities before publication. Its role is distinct from the fixed control fixtures used by workspace verification.
4. **Generate the conformance OCI fixture.** Build its workload from the current checkout for baseline x86-64 musl on the coordinator, and construct the OCI archive from the checked-in fixture recipe inside the prepared lab. Sync the workload and recipe to remote-only nodes; those nodes do not compile them. The generated archive replaces `NESTLET_OCI_ARCHIVE` only in the derived environment. The configured archive is neither read nor changed, and no assets are downloaded.
5. **Content-address and publish atomically.** Identity includes the inputs that affect the prepared lab, disk roles, current guest binaries, the generated fixture's workload and recipe, and preparation format. Use a rig-owned cache, lock concurrent preparation by identity, build in a private temporary directory and atomically publish only after validation. A mismatch or incomplete entry is never accepted. Record the identities in each run report. Do not delete user-owned inputs or caches.
6. **Use one prepared lab per node.** Hand the prepared environment to the existing isolated runners and synchronize the derived assets to selected SSH nodes, checking digests before dispatch. Remote-only configurations keep working: preparation runs on a selected node with the coordinator-built guest binaries; a node lacking prerequisites is refused, not given stale assets. Preserve existing timeout, cancellation and per-node resource bounds.
7. **Bound a separately managed remote copy cache.** Use a new, explicitly marked remote namespace; do not reclaim the existing unmarked copies, locally prepared caches, configured inputs or unrelated data. Each run protects its copy throughout synchronization and remote-agent lifetime, including worker cleanup after disconnect. Cleanup only considers complete marked entries, obtains an exclusive nonblocking lock before removing any, skips entries in use and retains the two newest inactive entries. Fail before scheduling if protection cannot be established. Concurrent publication and cleanup must not expose or delete a partial or active copy.

Rebuilding a generic Debian disk was rejected because it drops the configured disk's state and build tools. Mutating the input disk was rejected because it affects other hosts and runs. Pinning only a protocol capability was rejected because an older compatible agent can still execute different code.

## Risks / Trade-offs

- An existing guest may lack the control capabilities needed to update itself → fail with a diagnostic; no unsafe fallback or promise that arbitrary disks can be migrated.
- Preparation boots and seals two guests and may take minutes → cache by content; enforce configured resource budgets and timeouts.
- Initramfs layouts and archive metadata vary → accept only layouts that can be reconstructed and verified; fail before scheduling otherwise.
- A crash or concurrent run can leave partial state → private staging, identity locks, atomic publication and tests for interruption; never delete unrelated processes or assets.
- A guest may claim a version without running the intended binary → verify content and negotiate through a fresh boot, not a version string alone.

## Migration Plan

The existing lab environment remains the source of the baseline. Add preparation to `verify.sh real` via the rig, retain the previous immutable inputs, and report actionable missing prerequisites. Rollback uses the earlier rig version and the untouched original environment; fixed workspace fixtures remain independently managed.
