# Proposal

## Why

An embedded SDK runtime keeps images, disks and snapshots in RAM and loses them when it closes. Starting a machine from `python` with the published 0.7.1 SDK peaked at 3,505 MiB of storage and held 1,610 MiB once running, and every run downloads and prepares the image again.

Snapshots cannot carry work to a later run, and neither snapshots nor forks work on machines started from an image, which is how most callers start one.

## What Changes

- **Lower preparation peak.** Preparing an image reuses the layers already stored and releases intermediate files early. Installed hosts benefit too.
- **SDK data directory.** Embedded runtimes keep downloaded images and disk snapshots in `$XDG_STATE_HOME/nestlet/sdk` (by default `~/.local/state/nestlet/sdk`). Callers can choose another directory. Programs of the same user share it.
- **Image cache limit.** Pulled images are evicted, least recently used first, above 20 GiB by default. Built, committed and loaded images, and whatever a snapshot needs, are never evicted.
- **Machines stay temporary.** Machine disks and forks live in a directory of each runtime inside the data directory. Closing the runtime removes it; if the process was killed, the next runtime does. Embedded runtimes no longer keep them in RAM.
- **Disk snapshots.** A snapshot that holds only the disk survives the runtime that took it. A later run starts a new machine from it with a normal boot.
- **Snapshots and forks of image machines**, in embedded runtimes and installed hosts.
- **Snapshot listing** in the API, both SDKs and the CLI.
- **BREAKING:** `snapshot(name)` saves the disk only. Saving memory as well becomes `{ memory: true }`. `nestlet snapshot` changes the same way and gains `--memory`.
- **BREAKING:** an embedded runtime leaves images and disk snapshots on disk after it closes.

Not included: memory snapshots of image machines or across runs, an in-memory-only mode, sharing snapshots between the SDK and an installed host, and exporting snapshots.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `sdk-embedded-runtime`: persistent data directory, cache limit and temporary machine files.
- `machine-checkpoints`: disk snapshots, starting from them, listing, and image machine support.
- `shared-directory-volumes`: the sharing choice applies to forks and memory snapshots.
- `machine-images`: preparation holds no redundant copies.
- `host-state`: disk snapshots are recorded in the database.
- `sdk-bundled-engine`: the engine still needs no persistent cache, which now differs from image data.
- `typescript-workspace-client`: a snapshot is a third machine source.
- `workspace-cli`: snapshot commands.

## Impact

- `crates/nestlet-runtime`, `crates/nestlet-vmm`, the native ABI (new version), `crates/nestlet-ffi`, `crates/nestlet-node`, both SDKs and the CLI.
- Protobuf: a snapshot kind, a snapshot source in `CreateMachine`, `ListSnapshots` and a `disk_snapshots` capability. The changed default needs a `Breaking-API` trailer.
- The host database gains a table, so an older host refuses an upgraded store.
- Needs host and engine 0.7.0, then SDKs 0.8.0.
