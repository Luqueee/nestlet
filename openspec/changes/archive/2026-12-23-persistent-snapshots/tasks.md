# Tasks

## 1. Lower the preparation peak

- [x] 1.1 Add a repeatable measurement of peak and steady storage for `alpine` and `python`; record the baseline.
- [x] 1.2 Reuse stored layers during preparation without copying; test that a stored layer cannot be modified.
- [x] 1.3 Release the packed input when the preparation VM stops; test failure and cancellation.
- [x] 1.4 Determine whether the final conversion can avoid two coexisting disks; implement it or record why not.
- [x] 1.5 Measure again, run the real QEMU suite and the rig, and open the pull request.

## 2. SDK data directory and temporary machines

- [x] 2.1 Resolve and validate the data directory: default, option, `NESTLET_DATA_DIR`, ownership, mode and remote filesystem.
- [x] 2.2 Open the image catalog and prepared disks there in embedded runtimes; test two processes pulling and starting the same image.
- [x] 2.3 Keep machine disks, forks, imported disks and memory snapshots in a session directory, removed on close or by the next runtime.
- [x] 2.4 Fail guest writes that find no space instead of pausing the machine.
- [x] 2.5 Evict pulled images above the limit; test last use, pins, images that cannot be pulled again and an image larger than the limit.
- [x] 2.6 Expose the options in the native ABI and TypeScript; reject them with an external host.
- [x] 2.7 Verify that after `SIGKILL` the next runtime removes the machine disks and the data directory stays usable. Open the pull request.

## 3. Disk snapshots and image machines

- [x] 3.1 Establish which identity an image machine writes to its disk and how to reset it without a shell; record the result in the design.
- [x] 3.2 Add the snapshot kind, the snapshot source, `ListSnapshots` and the capability to the API; regenerate both SDKs.
- [x] 3.3 Capture, publish, list, remove and recover disk snapshots of system and image machines; test interruption at each step.
- [x] 3.4 Start machines from a disk snapshot, with new resources, network and mounts; test after an engine change.
- [x] 3.5 Allow forks of image machines.
- [x] 3.6 Pin prepared disks used by snapshots; test eviction, `prune` and image removal from another process.
- [x] 3.7 Keep snapshot records in the data directory's database; refuse one written by a newer SDK, naming `dataDir`.
- [x] 3.8 Move Go to the new native ABI with `DataDir`, the cache limit and `NESTLET_DATA_DIR`.
- [x] 3.9 Expose everything in TypeScript, Go and the CLI, with completion and help.

## 4. Verification and documentation

- [x] 4.1 Add conformance scenarios: snapshot in one process and start in another, list, remove, wrong kind, and fork of an image machine. Run them in both SDKs, embedded and against a real host.
- [x] 4.2 Verify that an installed host's disk snapshots survive a daemon restart and stay private to their owner.
- [x] 4.3 Measure memory, disk use and start time for `alpine` and `python`: first run, cached image and snapshot.
- [x] 4.4 Document locations, limits, secrets on disk, the two breaking changes and what stays temporary.
- [x] 4.5 Run the repository checks, the real QEMU suite, the rig on both nodes and `openspec validate --all --strict`.
