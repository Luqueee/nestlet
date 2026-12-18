## Why

Since the graceful shutdown (SIGTERM, SIGINT, SIGHUP), a host that is killed with SIGKILL, or crashes, still orphans its QEMU processes: the VMs of its machines and the image preparation VM keep running and keep their run files. `--managed` sweeps its process group and systemd kills the cgroup, but a foreground host or a plain `kill -9` is not covered.

## What Changes

- Every QEMU the host starts asks the kernel (`PR_SET_PDEATHSIG`) to be killed with the host. They are all forked by one long-lived thread, because the signal follows the forking *thread*, and the threads of the blocking pool are retired when idle.
- Each instance directory records its host (pid and process start time) when it is made, and the machine (pid and start time) once one runs in it. A starting host kills a recorded machine whose host is gone, only if the machine still has the recorded start time, and removes the directory. It looks under `<cache>/.run` and `<store>/hosts/*/run`.
- Unchanged: the `--managed` group sweep, the graceful shutdown and the fault-injection hooks.

## Capabilities

### Modified Capabilities
- `machine-workloads`: a host that dies without shutting down does not leave VMs behind.

## Impact

`nestlet-vmm` (`spawner`, `orphans`, `qemu/launch.rs`), `nestlet-runtime` (`resources.rs`, `system_disks.rs`, `host_grpc.rs`); tests: unit tests of both modules and real-QEMU SIGKILL tests. No API change.
