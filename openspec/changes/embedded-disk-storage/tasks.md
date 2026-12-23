# Tasks

## 1. Lower the preparation peak

- [ ] 1.1 Add a repeatable measurement of peak and steady storage for `alpine` and `python`; record the baseline.
- [ ] 1.2 Reuse stored layers during preparation without copying; test that a stored layer cannot be modified.
- [ ] 1.3 Release the packed input when the preparation VM stops; test failure and cancellation.
- [ ] 1.4 Determine whether the final conversion can avoid two coexisting disks; implement it or record why not.
- [ ] 1.5 Measure again, run the real QEMU suite and the rig, and deliver this section as its own pull request.

## 2. Disk-backed runtime storage

- [ ] 2.1 Open unnamed files in `/var/tmp`; reject missing, read-only, tmpfs and unsupported filesystems with an actionable error.
- [ ] 2.2 Add the table of logical names with publish-without-overwrite and rename; test concurrent publication.
- [ ] 2.3 Move the image catalog, preparation, disk store and snapshots to it in embedded mode; keep installed hosts unchanged.
- [ ] 2.4 Enforce the byte limit on runtime writes and report a guest stopped by a full filesystem.

## 3. In-memory mode

- [ ] 3.1 Add the storage mode to the native ABI with a new version; test the mismatch error.
- [ ] 3.2 Expose it in TypeScript and Go, including `NESTLET_STORAGE` for the facade; reject it with external hosts and reject unknown values.

## 4. Verification and documentation

- [ ] 4.1 Run embedded conformance for both SDKs in both modes, with import, snapshot, restore and fork.
- [ ] 4.2 Verify that `SIGKILL` frees the disk space, and that in-memory mode opens no disk-backed runtime file.
- [ ] 4.3 Measure memory, disk use and start time for `alpine` and `python` in both modes.
- [ ] 4.4 Document the default, the in-memory option, container requirements and data-recovery limits; state the change in the release notes.
- [ ] 4.5 Run the repository checks and `openspec validate --all --strict`.
