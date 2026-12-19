# Proposal

## Why

The owner decided on 2026-12-19 that anything the CLI can do with machines, the SDKs can do through the same gRPC API served by the host: no machine logic in the CLI. `nestlet run IMAGE` without a command breaks that rule: it reads the image with `InspectImage` and computes the default argv itself before `RunMachineProcess`, which the SDKs cannot reuse. Nothing enforces the rule.

## What Changes

- `ProcessStart` of `RunMachineProcess` gains `image_default` (field 8), mirroring `StartMachineWorkloadRequest.image_default`. The host resolves it with the code the primary workload uses; an `argv` together with it is `INVALID_ARGUMENT`.
- The CLI sends `image_default` and no longer inspects the image or imports host internals for it.
- The Go and TypeScript SDKs expose it as `ProcessOptions.ImageDefault` / `imageDefault` of `Spawn` / `spawn`, with an empty argv.
- Conformance scenarios for the default command and for its refusals; both runners support the option.
- A test that the CLI's machine-facing modules use only the generated wire types and client, and `install`.

## Capabilities

### Modified Capabilities
- `machine-workloads`: a process start can ask for the image's default command.
- `architecture-governance`: the CLI is a client of the machines API, checked.

## Impact

`api/nestlet/machines/v1/process.proto`, `crates/nestlet-runtime/src/{cli,host_grpc/machines}`, `sdks/{go,typescript}`, `api/conformance`, `docs/`. Additive on the wire; the CLI's message for an image without a default command is now the generic attachment failure.
