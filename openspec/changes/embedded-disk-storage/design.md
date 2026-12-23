# Design

## Context

`RuntimeStorage` is one anonymous tmpfs, limited to 16 GiB, that holds everything a runtime writes. The peak comes from several copies of the same image existing at once: the downloaded layers twice, the packed input of the preparation VM, and the resulting disk while it is converted.

## Goals and non-goals

Goals: lower the preparation peak, and make resident memory independent of image size and of what the guest writes.

Non-goals: a persistent cache between runs, secure erasure, encryption at rest, a configurable directory, or a change to the store format of installed hosts.

## Decisions

### 1. Remove copies first

This step ships and is measured on its own, because both storage modes and the installed host benefit from it.

- Link a layer into the catalog instead of copying it.
- Release the packed input as soon as the preparation VM stops.
- Investigate whether the converted disk can be produced without the overlay and the result coexisting. If it cannot, record why and keep the conversion.

The expected peak for `python` is between 1.6 and 2.7 GB, depending on the conversion. This is an estimate, not a requirement.

### 2. Unnamed files for large data

Layers, disks and snapshots, including snapshot memory, are opened with `O_TMPFILE | O_EXCL` in `/var/tmp`. Such a file never has a name, `O_EXCL` prevents giving it one, and the kernel frees it with its last descriptor. No watchdog or cleanup on the next start is needed, including after `SIGKILL`.

`/var/tmp` is used because `/tmp` is a tmpfs on many distributions, which would put the data back in RAM. The runtime checks the filesystem type and rejects tmpfs.

Metadata, sockets, manifests and engine assets stay in the existing anonymous tmpfs.

Alternatives considered:

- Named files deleted on close: they survive `SIGKILL`.
- A loop-mounted filesystem: it needs root.
- Relying on swap: it is not available everywhere and still counts against memory limits.

### 3. A table of names instead of links

Unnamed files cannot be linked or renamed, and the image catalog, disk store and snapshots publish with both operations. `RuntimeStorage` keeps a table from logical path to open file. Publishing adds a name without overwriting an existing one; renaming moves the entry. The stores call this interface. Installed hosts keep using the filesystem.

QEMU and `qemu-img` already receive disks as inherited descriptors in embedded mode, so they need no path. Any step that still opens a path must be converted before the mode is enabled.

### 4. Limits

The tmpfs size enforces today's limit. On disk, the runtime counts the bytes it writes and stops at the same 16 GiB limit. Guest writes happen inside QEMU, so they are bounded by each disk's virtual size and by the free space of the filesystem, not by that count.

QEMU pauses a machine by default when a disk write finds no space. The implementation must report this as a failure instead of leaving the guest waiting.

### 5. Choosing the mode

| Use | In-memory mode |
|---|---|
| TypeScript client | `createNestletClient({ storage: 'memory' })` |
| Go client | `nestlet.Connect(ctx, nestlet.InMemoryStorage())`, and the same for `OpenLocal` |
| TypeScript `Machine` and `Image` facade | `NESTLET_STORAGE=memory`, next to the existing `NESTLET_SOCKET` |

The default is `disk`. The mode is fixed for the lifetime of the runtime. Combining it with an explicit external host is an error, because that host owns its storage.

## Risks

- **Data reaches the disk.** Freed blocks may be recoverable, and snapshot memory can contain secrets. The in-memory mode and the documentation address this; the default does not.
- **Upgrade changes behavior silently.** Applications that relied on RAM-only storage must opt in. The release notes state it first.
- **Containers.** `/var/tmp` may be small, read-only, a tmpfs or on a filesystem without `O_TMPFILE`. The operation fails and names the option.
- **Slow disks.** Startup may be slower. It is measured in both modes before release.

## Rollout

Decision 1 lands first in its own pull request. Decisions 2 to 5 land together, because a partial version would mix guarantees. Both modes run the same conformance scenarios.
