# Tasks

## 1. Harness and skip accounting

- [x] 1.1 Add the conformance harness in `crates/nestlet-runtime/tests/conformance/harness.rs`: harness type, declared required capabilities, `Passed`/`Skipped` outcomes, a backend registry selected by `NESTLET_TEST_BACKEND` (default `qemu`, unknown name fails) and the aggregated report table. Verify with unit tests: skip for an undeclared capability passes, skip for a declared capability fails, a failing case fails, an unknown backend name fails.
- [x] 1.2 Promote the test backend from `introduce-vmm-backend` to shared test support with scripted behaviors (`Ready`, `ExitBeforeReady`, `InvalidReady`, `NeverReady`, `IgnoreTerminate`). Verify each behavior is observable through `Workspace::start`/`stop`.

## 2. Lifecycle tier

- [x] 2.1 Implement lifecycle cases: ready and owned cleanup, premature exit, invalid readiness, never ready (bounded), bounded stop, unconfirmed stop reported truthfully, concurrent instance isolation, unsupported platform and forwards rejected before any resource exists. Verify they run in `cargo test --workspace` without KVM, and that the report lists each case.
- [x] 2.2 Add negative tests with a deliberately lying test backend (for example stop returns success while the machine is still running); verify the suite fails for each lie.
- [x] 2.3 Register real QEMU for the lifecycle tier as opt-in. Verify on the KVM host with the documented readiness fixture.

## 3. Guest tiers

- [x] 3.1 Move the backend-neutral real tests from `tests/real_qemu.rs` into `tests/conformance/{guest,network,images}.rs` by renaming first, then rewiring setup; classify each against D2 and record the old-test to case mapping in the change description. Verify the count reconciles (12 old tests, none dropped or duplicated) and the crate compiles.
- [x] 3.2 Replace QEMU literals in moved cases with the harness: the backend constructor for `WorkspaceConfig`/`HostAssets`, and the declared resolver instead of `10.0.2.3`. Verify each moved case on the documented KVM host with its existing fixture and `--ignored`, and that the unchanged assertions pass.
- [x] 3.3 Move QEMU-only assertions (command line, `qemu-img` details, stub-script lifecycle tests) to `tests/qemu_specific.rs` or leave them in their unit files. Verify they still pass and are not referenced by shared cases.
- [x] 3.4 Change `tests/host_grpc/*` to build their `Host` through the harness backend, keeping their scenarios. Verify the ignored host gRPC, foreground and CLI smoke tests on the KVM host.

## 4. Documentation and integration

- [x] 4.1 Update `docs/runtime/README.md` and `README.md`: updated run commands for each tier, the `NESTLET_TEST_BACKEND` variable, how a backend registers and the pass rule, and an evidence statement naming the backend, host and fixture used. Verify that every documented command exists and runs, or is marked as not run.
- [x] 4.2 Run `bash scripts/test-verify.sh`, `bash scripts/verify.sh local` and strict OpenSpec validation. Report each guest case not run on the KVM host and any capability exercised only by the test backend.

## Workflow follow-up

- Implement only after `introduce-vmm-backend` is applied; the harness depends on its capabilities and test backend.
- Review before synchronizing or archiving the deltas.
