# Proposal

## Why

Leaving the shell of `nestlet run -it` deletes the machine, with its disk and everything installed in it. The owner decided on 2026-12-19 that this is the wrong default: leaving a `docker run -it` shell does not delete the container either. The CLI deletes the machine because the host has no lifetime that survives its creator: a STREAM machine is reclaimed after the grace period once its owner stream ends, and a LEASE machine when its lease expires.

## What Changes

- **Host.** A new ownership mode, `OWNERSHIP_MODE_DETACHED = 3`: the machine lives until `DeleteMachine` or until the host stops. No owner stream, no grace period, no lease. `OwnMachine` and `RenewMachineLease` on it are `FAILED_PRECONDITION`.
- **CLI.** `nestlet run` creates a detached machine by default. When the command ends, the machine keeps running and the CLI prints its ID and how to enter or remove it. `--rm` keeps today's behavior (stream ownership, deleted on exit). `--name NAME` names the machine.
- **New commands.** `nestlet exec [-i|-t|-it] MACHINE COMMAND...` runs a process in a running machine; `nestlet stop MACHINE`, `nestlet start MACHINE` and `nestlet rm [-f] MACHINE` use `StopMachine`, `RestartMachine` and `DeleteMachine`. `MACHINE` is a machine ID or name.
- **`nestlet ps`** gains a `NAME` column.
- **SDKs.** Go and TypeScript can create a detached machine (`ownership: "detached"`), and a handle to one does not delete it when closed or abandoned.
- **Not included:** machines do not survive a host restart (an upgrade, a reboot, `systemctl --user restart`). The host deletes them at shutdown as today, and the docs say so. Persistence is a later change.

## Capabilities

### Modified Capabilities
- `machine-workloads`: detached ownership (a new requirement).
- `machine-observation`: an observer can run a process.
- `workspace-cli`: `run` keeps the machine; `exec`, `stop`, `start`, `rm`; `NAME` in `ps`.

## Impact

`api/nestlet/machines/v1/workload.proto`, `crates/nestlet-runtime/src/{cli,host_grpc}`, `sdks/{go,typescript}`, `api/conformance`, `docs/`. Additive on the wire. A behavior change for CLI users: a machine left by `run` uses memory until `nestlet rm` or `nestlet stop`; scripts that relied on the deletion need `--rm`.
