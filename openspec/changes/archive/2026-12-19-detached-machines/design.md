# Design

## Decisions

- **A third ownership mode, not a long lease.** A lease would need a renewer; the CLI exits. `DETACHED` has no timer at all: only `DeleteMachine` and host shutdown end it. Graceful shutdown already destroys every machine, and the host-death sweep already ends the VMs of a killed host, so detached machines need no new cleanup path.
- **Running after exit, not stopped.** The owner chose that the machine keeps running when the command ends, as a devcontainer does, so `nestlet exec` enters it at once. `nestlet stop` frees its memory; `nestlet start` cold boots it from the disk it kept (`RestartMachine`, so memory and processes are gone; a machine with volumes cannot restart, as today).
- **`--rm` keeps the old path unchanged.** Stream ownership, `OwnMachine`, `DeleteMachine` on exit, Ctrl-C or `SIGTERM`/`SIGHUP`. A detached `run` keeps no owner stream and does not delete the machine on Ctrl-C either: Ctrl-C reaches the guest process, as today.
- **Names resolved with `ListMachines`.** The RPCs take only `machine_id`. The CLI accepts an exact machine ID first, else an exact name among live machines, found with `ListMachines`; the SDKs can do the same with their list call, so no logic is hidden in the CLI. An unknown or ambiguous reference exits nonzero and names it. No ID prefixes.
- **`rm` of a running machine needs `-f`**, as in Docker: without it, `rm` refuses a RUNNING machine and points to `stop` or `-f`.
- **What `run` prints.** After the command ends, on stderr and only when the machine stays: `machine <id> keeps running: nestlet exec -it <id> /bin/sh to enter, nestlet rm -f <id> to remove`. The exit code stays the process's.

## Risks

- Forgotten machines use RAM until removed. Mitigation: the message after every `run`, `ps` lists them; no automatic expiry, by decision.
- A host restart deletes them: documented in the CLI help and docs until persistence exists.
- Behavior change for scripts: they need `--rm`. Noted in the release notes.
