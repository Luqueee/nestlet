# Tasks

## 1. Review

- [ ] 1.1 Human review of the gating (feature plus config section), the three fault points and their observable behavior, and the conformance vocabulary before implementation.

## 2. Implementation

- [x] 2.1 Add the `fault-injection` feature to `nestlet-runtime` (off by default, enabled by no other feature) and the `faults` field of `System`; without the feature, config validation refuses a config containing it before the socket is bound; with it, print a start-up warning. Parse `qemu_terminate`, `guest_stop`, `cleanup` and `shutdown_timeout_ms` with `deny_unknown_fields` and validate modes, steps, `delay_ms`, `times` and the optional per-point `machine_name`. _Evidence: feature in Cargo.toml; `host_grpc/faults.rs` (+`faults/active.rs`, `faults/inert.rs`); refusal in `Config::validate_host`; warning in `faults::install`._
- [x] 2.2 Implement the decorators at the existing seams, compiled only with the feature: a `Machine` wrapper for `qemu_terminate` (`ignore`, `delay`), a `ProcessHost` wrapper for `guest_stop`, and `cleanup` hooks around `Instance::stop` and the process join of destroy (`fail`, `delay`), each counting `times` per matching machine and applying only to machines whose name equals `machine_name` when it is set. Apply `shutdown_timeout_ms` to machine launch. _Evidence: `FaultBackend`/`FaultMachine`, `Unconfirmed` process host, `Machine::cleanup` hooks in `destroy_locked`; `shutdown_timeout_ms` applied in `QemuRuntime::launch`/`boot_image`; deviation: the machine name reaches the backend through a thread-local `Scope` set around boot/restore, a fork child is not faulted._
- [x] 2.3 Rust unit tests for config parsing and refusal (default build refuses `faults`; feature build rejects unknown modes and steps) and for the per-machine `times` counting and the `machine_name` match (an unnamed machine never matches a filter). _Evidence: `tests/unit/host_grpc_faults.rs`, `host_grpc_launcher.rs` (default and feature builds), `a_default_host_refuses_faults_without_serving` in `tests/host_grpc.rs`._

## 3. Real-QEMU Rust tests

- [x] 3.1 `qemu_terminate` ignore: delete reports `CleanupFailed`, the QEMU process is still in the process table, resources and capacity are retained; after `times` are spent an explicit delete reaches `Destroyed` with no QEMU and an empty runtime directory. Repeat with the lease sweep and with loss of the owner stream as the retrying trigger. _Evidence: `real_qemu_fault_terminate_ignored_is_retained_then_retried` passed (delete, lease, owner loss)._
- [x] 3.2 `qemu_terminate` delay longer than the shutdown timeout: the first delete reports `CleanupFailed`, the VM then dies on its own and the retry reaches `Destroyed`. _Evidence: `real_qemu_fault_terminate_delayed_past_the_shutdown_timeout` passed._
- [x] 3.3 `guest_stop` unconfirmed with a running workload: stop of the machine fails with the internal error and the state is `CleanupFailed` with the guest untouched; delete ends the VM and reaches `Destroyed`. _Evidence: `real_qemu_fault_guest_stop_unconfirmed` passed._
- [x] 3.4 `cleanup` fail at `instance_stop` and at `processes`: retained then retried by delete, lease expiry and owner loss; `cleanup` delay: a concurrent delete, renewal, get and sweep race the stalled step without a second cleanup or an early success. _Evidence: `real_qemu_fault_cleanup_failure_at_instance_stop`, `..._at_processes`, `real_qemu_fault_cleanup_delay_races_concurrent_callers` passed._
- [x] 3.5 Name filter: with a fault on machine A (`machine_name`), machine B on the same host is deleted normally while A is retained, then retried. _Evidence: `real_qemu_fault_applies_only_to_the_named_machine` passed._
- [x] 3.6 Recorded-pid cleanup in `Drop` so a failed test cannot leave a QEMU the host was told to ignore. _Evidence: `Fx::drop` kills recorded and current QEMU children of the host._

## 4. Conformance

- [x] 4.1 Add the fixture `fault_host` and the `setup.system.faults` object to `scenario.schema.json`, the README vocabulary and the checker (`npm run check:conformance`). _Evidence: schema, README "Faults", checker pairing faults/fixture; `npm run check:conformance` passes._
- [x] 4.2 Add `faults.*` scenarios (`host: ["real"]`, fixtures `system_disk` and `fault_host`, `max_machines: 1`): terminate ignored then destroy retried, terminate delayed, unconfirmed guest stop then destroy, cleanup step failure retained then retried by destroy and by lease expiry, and capacity counted while retained. One scenario holds a faulty and a healthy machine on one host (`machine_name`). Each `verifies` points at a scenario of `host-fault-injection`. _Evidence: 10 scenarios in api/conformance/scenarios/faults.json (real only); `cleanupFailure` text is not exposed by either SDK's machine reply, so they assert state `cleanup-failed`; not yet run against a fault host._
- [x] 4.3 TypeScript real runner: provide `fault_host` from `NESTLET_FAULT_HOST_BIN` and launch that binary for scenarios that declare it. Go real runner: the same. Both skip naming the fixture when unset. _Evidence: TS `hosts.mjs`/`run.mjs` and Go `real.go`/`main.go`: fault host from NESTLET_FAULT_HOST_BIN, skipped naming `fault_host` otherwise (checked on fake and real without the variable in both runners)._
- [ ] 4.4 Confirm both SDKs report identical outcomes, states and `cleanupFailure` presence for every `faults.*` scenario.

## 5. Rig and verification

- [x] 5.1 `nestlet-rig`: build the host with `--features fault-injection` as a second binary, sync the fault binary to every node including the SSH VM, export `NESTLET_FAULT_HOST_BIN` to the runners there, keep `NESTLET_HOST_BIN` the default build, and add a check that the default build refuses a config with `faults`. _Evidence: `fault_host.rs`, cli/sync/agent/doctor: second build in `target/fault-injection`, synced as `nestlet-host-fault`, digest-checked, exported to runners, default-refuses check; `cargo clippy`/`cargo test -p nestlet-rig` pass; rig not run._
- [ ] 5.2 Run the real Rust tests with the feature, then the rig with the fault scenarios on every node (local and SSH VM); record per-scenario results and anything skipped.
- [x] 5.3 Document in the host README how to build and run the fault host, that it is test-only, and the `faults` schema. _Evidence: section "Host fault injection" in `docs/runtime/README.md`._

## 6. Close the convergence gaps

- [ ] 6.1 Update tasks 2.9, 3.2 and 3.3 of `converge-workspaces-on-machines` with the real-QEMU and SDK evidence: replace "covered only by the guest-simulated Rust tests" and "cleanup-failure races remain open/unverified" with what was proven and what stays untested (real kernel-level hangs of QEMU, workspace-path owner loss).
