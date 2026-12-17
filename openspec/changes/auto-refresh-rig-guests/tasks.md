# Tasks

## 1. Review and inputs

- [x] 1.1 Obtain human review of this proposal, design and scenarios before implementation; record approval and any unresolved compatibility constraints here. The user approved the presented design and continuation. Existing disks and fixed workspace fixtures must remain unchanged.
- [ ] 1.2 Define and document the supported lab input contract and required local and remote tools; verify missing and unsupported inputs fail with a named diagnostic before units run.

## 2. Prepare guest assets

- [ ] 2.1 Build the portable guest agent and helpers from the current source, with locked dependencies and no implicit downloads; test source changes, missing tools and portability rejection.
- [ ] 2.2 Derive isolated system and build disks by updating and sealing copies through the existing machine API; verify original-store hashes, retained disk contents and role-specific tools, and cleanup on boot, upload and seal failures.
- [ ] 2.3 Prepare and boot-verify the image-workload initramfs with the current agent and helpers; test content preservation, unsupported layouts and capability mismatch.
- [x] 2.4 Add content identities, locking and atomic verified-cache publication; test cache hits and invalidation, concurrent runs, interruption and recovery without deleting unrelated data. A real timeout removed its staging directory; two subsequent concurrent runs succeeded with one complete cache entry and the same identity. Configured input hashes remained unchanged.
- [x] 2.5 Generate and cache the approved portable OCI fixture from the current workload and recipe; do not require or modify the configured archive. Tested absent and incompatible archives, workload and recipe identity invalidation, local and remote-only preparation, and two concurrent cold runs sharing one completed cache entry.
- [x] 2.6 Bound managed remote copies with protection covering synchronization and worker lifetime, including disconnect cleanup. Keep the two newest inactive complete copies; skip locked copies, unmarked entries, symlinks, original inputs and the local cache. Fail closed if protection fails. The user approved this policy and its scenarios. Two concurrent real Go rig runs passed on the SSH VM. SSH checks covered active locks, foreign entries, symlinks and inherited worker locks; killing a real coordinator with SIGKILL while a remote worker was active retained its lock until agent cleanup.

## 3. Run and synchronize

- [ ] 3.1 Integrate preparation with the existing real-run and sync paths, including remote-only nodes; test digest mismatch, missing prerequisites, node budgets, cancellation and no stale fallback.
- [x] 3.1a Isolate each concurrent TypeScript rig run's generated sources, build output and agent reports without serializing its scenarios. Two simultaneous real runs each passed the same lease scenario with TypeScript locally and Go on the SSH VM; both reported one unit per node and 13 s wall time. Tests kill coordinators during a runner, TypeScript build and guest preparation, and check that active directories survive until their processes exit. Remote sync locking is scoped to one coordinator state directory; distinct coordinators or state directories are not covered.
- [ ] 3.2 Report prepared fixture identities and failures, and update the rig usage documentation; verify report contents and documented commands.
- [x] 3.3 Run both SDKs' real process and build scenarios with the system and build disks on local and SSH nodes; record results, original-store checksums, resource cleanup and unavailable node coverage. With the automatically generated portable OCI fixture, process scenarios passed 10/10 per SDK in 2m27s, and build scenarios passed 4/4 per SDK in 1m09s (local and SSH; TypeScript is local-only). Remote-only preparation and a Go scenario passed in 2m36s cold and 50s warm. An earlier sync overwrote the configured remote OCI with a temporary fixture; that copy was restored from the original local archive after checking both hashes. Subsequent isolated runs preserved the local and remote original OCI, disk, manifest and initramfs hashes. Timeout and SIGTERM tests removed staging and owned processes.

## 4. Integration verification

- [ ] 4.1 Run applicable repository and rig checks, strict OpenSpec validation and the isolated real-host scenarios; record failures, skipped scenarios and cleanup evidence. `scripts/test-verify.sh` and `scripts/verify.sh local` passed after fixture generation was added; earlier workspace tests failed once with `ImageInUse` and `WouldBlock`, respectively. Real timeout and SIGTERM checks removed staging and owned processes; two concurrent runs with the generated fixture passed with one cache entry. The pinned workspace suite later passed 7/7 checks in a fresh isolated VM; 3 macOS guest scenarios were skipped because that backend was unavailable. Read-only fixture inputs exposed a writable-copy permission error, fixed before the passing run.
- [x] 4.2 Keep fixed workspace fixtures and workspace parity as separate evidence; verify no change to their pins or production images. Pinned inputs were verified and rebuilt separately; original fixture pins and production images were not changed. The passing workspace suite alone does not establish parity with machines.
