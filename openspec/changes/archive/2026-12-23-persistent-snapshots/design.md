# Design

## Usage

```ts
await using m = await Machine.start({ image: 'python' });
await m.exec(['pip', 'install', 'pandas']);
await m.snapshot('python-pandas');
```

```ts
// A later run
await using m = await Machine.start({ snapshot: 'python-pandas' });
await using copy = await m.fork();
await Snapshot.list();
await Snapshot.remove('python-pandas');
```

An explicit client offers the same through `client.machines`, and takes the options: `createNestletClient({ dataDir: './.nestlet', imageCacheLimitMiB: 51200 })`.

Go mirrors it with `nestlet.Connect(ctx, nestlet.DataDir(dir))` and `Client.ListSnapshots`. The `Machine` facade reads `NESTLET_DATA_DIR`. The CLI uses `nestlet snapshot MACHINE NAME [--memory]`, `nestlet run --snapshot NAME`, `nestlet snapshots` and `nestlet snapshots rm NAME`.

## Where data lives

| Data | Location | Lifetime |
|---|---|---|
| Pulled images | `sdk/images` | Until evicted or pruned |
| Disks prepared from images | `sdk/prepared` | As their image |
| Built, committed and loaded images | `sdk/images` | Until removed or pruned |
| Disk snapshots | `sdk/snapshots` | Until removed |
| Snapshot records | `sdk/nestlet.db`, added with the snapshots | As their data |
| Machine disks, forks, imported system disks, memory snapshots, managed volumes, sockets | `sdk/run/<session>` | The runtime |
| Engine assets | Existing sealed memory files | The runtime |
| Machine and volume records | Memory | The runtime |

An installed host keeps its locations. Its disk snapshots go in `store/snapshots`; memory snapshots keep their current session lifetime.

## Decisions

### 1. Remove copies first

- The layers are staged as hard links. The index is copied, because it selects the image. The guest already checks every blob against its digest. Where links are impossible, such as across file systems, the copy remains.
- The staged layout is removed once the input disk is packed, and the input disk once the preparation VM stops.
- The output disk starts as a copy of the 832 KiB blank image instead of an overlay on it. It has no backing image, so it is published as it is and the final conversion disappears.

Measured with `bun run test:image-storage` for `python` on an installed host:

| | Before | After |
|---|---|---|
| Peak while preparing | 3,612 MiB | 2,019 MiB |
| Kept afterwards | 1,601 MiB | 1,602 MiB |
| Peak of a later start | 2,001 MiB | 1,602 MiB |

In an embedded runtime, where this is RAM, the `python` peak goes from 3,607 to 2,012 MiB and the `mysql` peak from 2,348 to 1,322 MiB.

Start times do not change beyond noise. The conversion did not make the disk smaller, so skipping it costs nothing. This ships in its own pull request.

### 2. A data directory separate from the daemon's

The SDK does not open the daemon's store. The system host's store belongs to root, and sharing the user host's store would tie the daemon and every SDK version to one schema at the same time.

The image catalog already serializes changes across processes with a file lock and pins, and the database already runs in WAL mode with concurrent openers. Embedded runtimes reuse both.

The directory is created with mode 0700. One owned by another user or accessible to others is refused.

SQLite WAL and file locks are not reliable on network filesystems. The runtime refuses a data directory on a filesystem it recognizes as remote and tells the caller to choose a local one.

### 3. Database versions

A newer schema is refused by an older SDK, as hosts do today. Two projects with different SDK versions can therefore share the default directory only while their schema matches. The error names the directory, both versions and `dataDir`. Schema changes are avoided when a file can carry the data.

### 4. A session directory for machines

Each runtime keeps its machines in a directory of its own below `sdk/run` and holds a lock on it. Closing removes the directory once every process has stopped. After `SIGKILL` the kernel drops the lock, and the next runtime that opens the data directory removes what is left; until then the space stays taken. The image catalog and the installed host already stage files this way.

Unnamed files in `/var/tmp` would free the space at once. They were dropped because sockets, shared directories and volumes need names anyway, so two mechanisms would coexist, and because a snapshot can be moved into place without copying only within one file system.

The caller may choose a directory on tmpfs, which keeps everything in RAM as before.

Guest writes are bounded by each disk's virtual size and by free space. By default QEMU pauses a machine whose write finds no space, and nothing resumes it. Disks are attached with `werror=report` instead, so the guest gets an I/O error, as from a failing disk, and its commands end with their own error. This also applies to installed hosts.

### 5. What a disk snapshot holds

Capture reuses fork's live capture: sync the guest, freeze the overlay, and continue on a new one. The `commit` path is not used because it computes an OCI layer in a build VM.

- **Image machines:** the snapshot stores the difference from the prepared disk of its image and records that disk's digest. The prepared disk is pinned until the last snapshot using it is removed.
- **System machines:** the snapshot stores a complete disk, since its base may be an imported disk that disappears with the runtime.

A snapshot of a machine that came from another snapshot stores its full difference from the image. Snapshots never depend on each other, so any of them can be removed.

Pinning the prepared disk by digest matters because its cache key includes the engine's guest files. After an SDK upgrade, a new preparation gets a new key while the snapshot keeps using the disk it was taken on.

Files are staged in the data directory, synced and moved into place. The database row is inserted first, as `creating`, which reserves the name in every process, and becomes `ready` once the files are in place and synced; only then does the snapshot exist. Deletion removes the row first. A later runtime removes staged files and `creating` rows whose process is gone, and files without a row.

Memory snapshots stay in the process that took them. Two processes can therefore hold a memory snapshot and a disk snapshot of one name; a process finds its own memory snapshot first.

### 6. Starting from a snapshot

A snapshot is a third source in `CreateMachine`, next to a system disk and an image. It is a normal boot with new resources, network and mounts. `restore` keeps its meaning: continue the memory of a memory snapshot. Using one kind in the other's place is refused rather than converted.

A snapshot of a system machine boots once to reset its identity and once for use, like a fork. Image machines boot once. Checked on real machines: Nestlet writes no identity to their disk. The hostname, boot ID and entropy live in RAM, and two machines started from one snapshot differ in the last two. What remains is what the image or the user wrote, such as SSH host keys. Those are kept, because a snapshot is expected to preserve the user's files, and the documentation says so.

### 7. Wire compatibility

An older host ignores the snapshot kind and would save memory. `Snapshot.contains_memory` already tells the kinds apart, so the message has no second field for it. Clients therefore require the `disk_snapshots` capability before asking for a disk snapshot or a machine from one, and fail otherwise.

Directory mounts are never part of a disk snapshot, like `commit`. The new machine names its own mounts.

### 8. Eviction

Eviction runs after a pull and when a runtime opens. It removes pulled images that no process, machine or snapshot uses, oldest use first. A pull holds its image until the machine does, so one larger than the limit still runs and becomes a candidate afterwards. An entry is moved to staging before it is deleted, so a process killed halfway never leaves part of one in its place. The time of last use is that of the file each user of an image locks. Each prepared disk records the digest of its image, and disks whose image is gone are removed first. Images that cannot be downloaded again are never candidates; `prune` keeps its current meaning.

## Risks

- **Two processes, one directory.** Races between eviction, snapshot removal and machine start could remove a disk in use. Pins are taken under the catalog lock, and tests run two processes against one directory.
- **Secrets on disk.** A disk snapshot contains credentials the guest wrote. Files are private to the user but not encrypted, and freed blocks may be recoverable. Documentation says so.
- **Disk growth.** Snapshots have no limit. Listing reports the size of each.
- **Slow disks.** Startup may be slower than RAM. It is measured below.
- **Layers of a system disk.** Each live capture of a system-disk machine, by a snapshot or a fork, adds a layer to the disk of the running source. The embedded launcher accepts 16 layers, so the fifteenth capture is refused with `FAILED_PRECONDITION` before it changes the source, which can still restart. Merging layers is left for later. Image machines are copied and add none.

## Measurements

Embedded TypeScript, one CPU and 512 MiB, on a local SSD (2026-12-23). The snapshot holds 50 MB of new data. Storage is the whole data directory. The SDK process peaked at 112 to 118 MiB in every case.

| Image | First run | Cached image | From snapshot | Taking the snapshot | Storage without / with it |
| --- | --- | --- | --- | --- | --- |
| `alpine` | 4.9 s | 0.9 to 1.1 s | 0.9 to 1.0 s | 80 ms | 22 / 71 MiB |
| `python` | 19.1 s | 1.6 to 1.7 s | 0.9 s | 84 ms | 1600 / 1649 MiB |

A system-disk snapshot copies the disk: 0.9 to 1.3 s for one of 969 MiB.

## Rollout

1. Lower preparation peak.
2. Data directory, cache limit and temporary machine files, in the runtime, the native ABI and TypeScript.
3. Disk snapshots, image machine forks, API, SDKs and CLI. Go takes the new ABI and the options of step 2 here, because its native library is checked in and each rebuild adds 77 MB to the repository.

Each is a pull request. The release waits for all three. Memory snapshots of image machines are a later change.
