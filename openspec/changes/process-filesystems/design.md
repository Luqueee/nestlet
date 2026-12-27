## Context

`process/environment.rs` mounts, per workspace process, a read-only tmpfs on `/dev` with `null`, `zero`, `random`, `urandom`, and procfs with `hidepid=2,subset=pid`. The statistics opt-in drops `subset=pid` and adds a PID namespace and reduced capabilities.

## Goals / Non-Goals

**Goals:** common tools work in `run`, `exec` and the SDKs without a setting.
**Non-Goals:** a boundary inside the machine, `/sys`, making isolation the default, system disks, macOS guests.

## Decisions

- **Drop `subset=pid` always.** Rejected: turning the opt-in on by default, which removes capabilities from image root and does not reach the SDK unary `exec`.
- **The image root is bind mounted onto itself**, so `/proc/mounts` has an entry for `/` and BusyBox `df /` works.
- **`/dev/shm`**: a tmpfs, mode 1777, `nosuid,nodev,noexec`, the kernel's default size (half of the machine's memory). It is private to the process that started it, like the rest of these mounts.
- **`/dev/pts`**: a new `devpts` instance; `/dev/ptmx` links to `pts/ptmx`.
- A non-root process is given ownership of its standard streams, or it could not reopen `/dev/stdout`.
- `/dev/fd`, `stdin`, `stdout`, `stderr` are links into `/proc/self/fd`; `full` and `tty` are device nodes. No block device is added.

## Risks / Trade-offs

- A non-root image user now reads guest-wide statistics, the kernel command line and read-only `/proc/sys`. No agent secret was found there; `hidepid=2` still hides other users' processes.
- `/dev/shm` is not shared between two `exec` of one machine → documented; sharing needs a per-machine mount namespace, a larger change.
