## Context

The file API moves one regular file of at most 64 MiB (16 MiB by default on download), holds it in memory, does not create parents and does not reach macOS guests. `RunMachineProcess` already streams binary stdin and stdout with no size limit.

## Goals / Non-Goals

**Goals:** files and directories, both directions, no size limit, no host change.
**Non-Goals:** machine to machine, stdin/stdout as a side, glob patterns, stopped machines, progress bar, ownership options.

## Decisions

- **Tar stream over exec**, as `kubectl cp` does: `tar` runs in the guest, the CLI reads and writes the archive with the `tar` crate that `nestlet-runtime` already has. No `tar` program is needed on the computer. Rejected: the file API (limits above, would need directory calls and a wire change); volumes (must exist before the machine).
- **The guest is not trusted.** Local extraction uses the crate's checked unpack (`unpack_in`), which refuses names and links that leave DEST. Device and FIFO entries are skipped with a warning.
- A small `sh` script in the guest answers whether DEST is a directory before the transfer. Paths are passed as arguments, never put into the script text.

## Risks / Trade-offs

- Images without `sh` or `tar` (distroless) cannot be used → clear error.
- A copy is not atomic → nonzero exit; the user repeats it.
- On a macOS host, standard input of a process moves about 1 MiB/s (`exec -i` too), so a large copy into a machine is slow → a host limit, outside this change.
- Creating symbolic links on Windows can need developer mode → report the entry and exit nonzero.
