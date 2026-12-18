## Why

`nestlet-host` handles no signal. SIGTERM or SIGINT kills it at once and the QEMU processes of its machines, running or still starting, are orphaned. Only `--managed` (process-group sweep) and a systemd cgroup kill hide this; a foreground host, or any supervisor that signals the host alone, leaks VMs and their run files. A real test saw "a QEMU process outlived its host" after a SIGTERM during a start.

## What Changes

- On SIGTERM, SIGINT or SIGHUP the host stops accepting connections and machine starts, destroys every machine it owns (a start in progress is cut short), waits for the VMs to be gone within a bound, and exits 0. A second signal or the bound kills what is left and the host exits non-zero. A VM whose cleanup cannot be confirmed is reported and also makes the exit non-zero.
- `nestlet setup` writes `KillMode=mixed` and `TimeoutStopSec` above the host's bound into `nestlet.service`, so systemd signals the host alone first and kills the rest of the cgroup only after the timeout.
- The `--managed` supervisor is unchanged: its group sweep stays as the backstop.

## Capabilities

### Modified Capabilities
- `machine-workloads`: host shutdown is a lifecycle event with the same cleanup guarantees.
- `host-installation`: the host shuts down on termination signals; the service unit lets it.

## Impact

`host_grpc.rs`, `host_grpc/machines.rs`, `bin/nestlet-host.rs`, `cli/setup.rs`; tests: unit tests of the machine service and real-QEMU shutdown tests. No API change: a start refused during shutdown fails with `UNAVAILABLE`.
