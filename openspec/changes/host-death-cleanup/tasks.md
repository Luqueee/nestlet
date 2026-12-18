# Tasks

## 1. Implementation

- [x] 1.1 `spawner`: a long-lived thread forks machine QEMUs with `PDEATHSIG(SIGKILL)` and the parent check.
- [x] 1.2 `orphans`: record the host and machine (pid and start time) per instance directory; reap those of dead hosts.
- [x] 1.3 Reap `<cache>/.run` and `<store>/hosts/*/run` on start.

## 2. Verification

- [x] 2.1 Unit: the child outlives the thread that asked for it and dies with its process; the sweep kills only a matching start time.
- [x] 2.2 Real QEMU: SIGKILL with a running machine and during image preparation leaves no VM; the next host removes the instance directories.
