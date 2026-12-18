# Design

## Context

`serve_host` serves until its process dies. Machines are cleaned by lease expiry, owner loss and destroy, all driven by that process; nothing runs on SIGTERM. A start holds its machine's lock for the whole boot (up to the start timeout) in a blocking thread and cannot be cancelled except by ending its VM.

## Decisions

1. **Signals.** `serve_host` installs SIGTERM, SIGINT and SIGHUP handlers before anything else. The first one ends the serve loop and begins shutdown; a second one aborts it.
2. **Order.**
   1. The gRPC server is told to stop accepting (`serve_with_incoming_shutdown`) but keeps answering its open connections, so owners see their machines end. Operations that boot a VM (create, fork, restart, restore, build) now fail with `UNAVAILABLE`.
   2. The machine service repeatedly tries every machine's lock and runs the destroy path of expiry (`destroy_locked`, with its fault-injection steps), so processes, VM and files are cleaned as for any destroy. A machine whose cleanup fails stays `CLEANUP_FAILED` and is retried, as expiry retries it.
   3. A machine that cannot be locked is busy. A boot in progress is cut short by SIGKILL of the host's child processes (the VM, the image-preparation VM, helpers); its own failure path then cleans up. Another operation is given two seconds first. This is the only way to cancel a boot.
   4. Done when every machine is destroyed and no boot is running; the host drops the service (releasing its scratch directory) and exits 0.
3. **Bound.** 40 s (`SHUTDOWN_BOUND`: the 30 s a machine's own teardown may take plus margin). When it passes, or on a second signal, the host SIGKILLs its remaining children, waits up to 5 s and exits non-zero. Unconfirmed cleanup is never reported as success: the exit is non-zero and the log names the cause.
4. **Exit.** 0 only if every machine is confirmed destroyed without force; otherwise 1. The runtime is shut down in the background so a blocking thread stuck behind a killed process cannot delay the exit.
5. **Same under activation and foreground.** The listener is dropped on shutdown; under socket activation systemd keeps the socket, so clients queue until the unit is started again.
6. **Unit.** `KillMode=mixed` delivers SIGTERM to the host only and SIGKILL to the remaining cgroup after `TimeoutStopSec`, set to the bound plus 20 s. `--managed` signals its whole group and sweeps it after its own grace; the host now cleans itself and the sweep is a backstop.

## Risks

- Killing the host's children cuts short other operations (a long command in a machine); they are being destroyed anyway.
- The managed supervisor's 10 s grace is shorter than the host's bound; a cleanup that takes longer is ended by the sweep (as before this change).
