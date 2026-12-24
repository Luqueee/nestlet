## Why

`nestlet fork` prints the ID of a copy that the host removes a few seconds later, 3 by default. A fork always belongs to an owner stream, and the command ends without opening one. No request can ask for anything else.

## What Changes

- `ForkMachineRequest` gets the `ownership_mode` that `CreateMachineRequest` already has. Without it, a fork behaves as before.
- `nestlet fork` asks for a detached machine, as `nestlet run` does without `--rm`.
- A fork still ends when its host stops, as `machine-workloads` already says.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `machine-workloads`: detached ownership covers forks.

## Impact

One new field in the API, the host, the CLI and the generated files of the SDKs. The public methods of the SDKs do not change: they own their forks with a stream.
