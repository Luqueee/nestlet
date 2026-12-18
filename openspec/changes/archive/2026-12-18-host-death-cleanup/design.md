## Context

`PR_SET_PDEATHSIG` is delivered when the thread that forked the child exits, not when the process does. tokio's blocking pool retires idle threads, so a QEMU forked from it would die while its machine is in use.

## Decisions

- **One spawner thread.** `nestlet-vmm::spawner` is a thread that lives as long as the process; it forks every machine QEMU from requests sent over a channel. The child arms `PDEATHSIG(SIGKILL)` in `pre_exec` and checks `getppid()` against the host's pid, which closes the race of a parent that died before the call.
- **Short helpers are not routed through it.** `qemu-img` and `mkfs.ext4` are awaited with a bound and end in seconds; an orphan finishes by itself, holds no VM and its directory is removed by the sweep below. The image preparation VM is a machine and goes through the spawner.
- **Record in the instance directory, not in a session lock.** `machine.owner` holds `<host pid> <host start>` (written by `Resources` when the directory is made) and, once a VM runs, ` <machine pid> <machine start>`, start times being field 22 of `/proc/<pid>/stat`. The host is gone when no live process has that pid and start time. This needs no lock, also covers hosts started by hand (whose scratch directory is never removed wholesale) and a live machine no longer blocks the proof that its host is gone.
- **Where it sweeps.** `HostScratch::open` reaps `<store>/hosts/*/run` before its own checks, and the host reaps `<cache>/.run` when it is built. A directory without a record, of a live host, or whose machine cannot be confirmed ended is left alone.
- **Never by pid alone.** A recorded machine is killed only if its pid has the recorded start time.

## Risks

- The record is read through `/proc`; on another OS it is skipped and only PDEATHSIG-less platforms lose the backstop (QEMU is Linux-only).
- A host in another PID namespace sharing the cache would look dead. Hosts of different namespaces must not share a cache.
- A host with no `run_root` keeps instance directories in `TMPDIR`, which is not swept; the machine itself still dies with the host.
