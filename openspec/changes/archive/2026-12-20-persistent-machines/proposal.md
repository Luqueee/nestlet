# Proposal

## Why

A detached machine (`nestlet run` without `--rm`) outlives its CLI but not its host: stopping the host (an upgrade, a reboot, `systemctl --user restart nestlet.service`) destroys it with everything installed in it. Docker keeps a container, with its writable layer, across a daemon restart. Today that makes `exec`, `stop` and `start` unreliable exactly when a user comes back to a machine after a day.

## What Changes

- **Kept machines.** A detached machine that can be restarted is kept when the host stops: the host powers its guest off gracefully and keeps its disks and a row in the store's database. Its VM, passt and guest processes are gone, as after `nestlet stop`.
- **A machine registry in the database** (schema 2). One row per kept machine: ID, name, image reference and digest, state, a `clean` flag, owner uid, creation time, and the **complete `CreateMachineRequest`** that made it (protobuf bytes, the same message as the API). Keeping the whole definition, not a few fields, means later features (volumes, labels, restart policy, `inspect`) need no new record format.
- **Where the disks live.** `<store>/machines/<name-of-instance>/`, in the durable store, not in the removable cache. A detached image machine is created there from the start. Its root overlay's base (`boot.qcow2` of the guest assets) and its workspace overlay's base (the prepared image disk, which lives in the cache) are **hard-linked into the machine directory** (copied when the cache is on another file system), so clearing the cache or removing an old guest version cannot orphan the overlays.
- **Restored at start.** The next host lists those machines as `stopped` with the same ID, name, image and resources. `nestlet start` cold-boots one (`RestartMachine`), with the kernel and initramfs of the currently installed guest assets; `exec` works once it runs; `rm` removes it and its row.
- **One owner per machine.** A kept machine's directory holds an exclusive `flock` for as long as a host has adopted it, so two hosts on one store never start the same disk and a host does not touch a machine another live host owns.
- **Which machines.** Detached, booted from an image, no volumes, never a fork or snapshot restore, offline or on the NAT network. Everything else is destroyed at host stop as today. Volumes stay out of this change: they are durable already, but a stopped machine releases them; recording mounts in the definition belongs to `shared-volumes`.
- **Never auto-started.** A kept machine stays `stopped` after a host restart even if it was running.
- **`clean`.** False from the moment a machine starts, true once its VM has exited (a stop or a guest that powered off). A machine whose host died (SIGKILL, crash, OOM) is `clean = false`: its disk may be inconsistent, so the next host removes it. A stopped machine of a dead host is restored.
- **A guest that does not power off** within the shutdown bound is killed and its machine destroyed, never kept with a disk written by a killed guest.
- **Unreadable or incomplete machine** (missing disk file, damaged row): removed and logged; it never stops the host.

No new RPC, field or capability. SDKs see `stopped` machines in `ListMachines`, and the CLI in `ps`.

## Capabilities

### Modified Capabilities
- `machine-workloads`: a detached machine that can be kept survives a host stop.
- `host-state`: the machine registry and its reconciliation.
- `host-installation`: the machines directory in the store.
- `workspace-cli`: kept machines across a host restart.

## Impact

`crates/nestlet-runtime/src/{state,host,host_grpc,host_grpc/machines,lifecycle,resources}.rs`, a `machines` module for the registry, `crates/nestlet-vmm` only if adoption needs a backend hook, conformance scenarios in both SDK runners (a host restart step), docs. Names of kept machines become unique per store, so two hosts sharing a store can no longer both hold a kept machine named alike.
