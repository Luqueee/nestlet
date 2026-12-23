# Proposal

## Why

Since NAT moved to passt (#172), a host without passt, or with `"nat": false`, refuses a NAT machine with `FAILED_PRECONDITION` and a message that says what to do. `nestlet run --network` never shows it. It first reads `NegotiateCapabilities`, and when `nat_network` is false it prints its own `host did not acknowledge networking; update the host and retry`, which sends the user to update a host that is current. The `workspace-cli` spec also still says NAT is off by default.

## What Changes

- The CLI no longer pre-checks `nat_network`. It sends `CreateMachine` and, when the host refuses with `INVALID_ARGUMENT` or `FAILED_PRECONDITION`, prints the host's message, as it already does for `RunMachineProcess`. Other failures keep the generic `network-enabled machine failed to start` or `machine failed to start`.
- The CLI's unused `NegotiateCapabilities` call goes.
- `docs/runtime/README.md` describes the new behaviour.

## Capabilities

### Modified Capabilities
- `workspace-cli`: a refused `--network` run reports the host's reason; NAT is allowed by default.

## Impact

`crates/nestlet-runtime/src/cli/{foreground,client}.rs`, `docs/runtime/README.md`. No wire change. Hosts that predate machines answer `CreateMachine` with `UNIMPLEMENTED`, so they still start nothing and get the generic message.
