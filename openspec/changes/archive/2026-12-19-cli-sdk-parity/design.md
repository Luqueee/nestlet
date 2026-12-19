# Design

## Decisions

- **Mirror the workload field.** `ProcessStart.image_default = 8` has the semantics of `StartMachineWorkloadRequest.image_default`: exactly one of it and `argv` (`INVALID_ARGUMENT`), `FAILED_PRECONDITION` for an image without a valid nonempty command, and `FAILED_PRECONDITION` with reason `UNSUPPORTED_FOR_IMAGE_MACHINES` on a system-disk machine. Resolution is `process::image_default_argv`, which `workload::start` now calls too; the argv is validated as a process start.
- **Shape before machine.** A start with both or neither is refused before the machine is looked at; a default start is validated with a placeholder argv, as the workload does.
- **SDKs carry no policy.** `imageDefault` is an option of `spawn`/`Spawn` taken with an empty argv; the host validates.
- **Enforcement as a test.** `architecture-policy.json` checks Cargo packages only, not modules, so a unit test of `nestlet-runtime` reads the `crate::` paths of the CLI's machine-facing files and compares them with an allowlist: `host_grpc::machines::wire` and `install`. `cli/setup.rs` and `cli/assets.rs` install the local host and are exempt.

## Risks

- The CLI no longer says "image has no executable default command"; it reports the generic attachment failure.
