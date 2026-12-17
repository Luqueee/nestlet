# Design

## Context

Cleanup of a machine ends in `Slot::destroy_locked` (`host_grpc/machines.rs`): it closes and joins the machine's processes, then calls `Instance::stop`, which reaches `Workspace::stop_child` (`lifecycle.rs`) and `Machine::terminate` of the VMM backend (`nestlet-vmm`, QEMU: `Child::kill`) and polls `exited` until the shutdown timeout (30 s). A failure sets `CLEANUP_FAILED` with a message and keeps every resource; the host retries on an explicit delete, on lease expiry (`expire`, which skips a machine mid-operation and tries again after another grace) and when the owner stream is lost. A guest process whose stop the agent does not confirm is counted `unconfirmed` (`ProcessHost::stop` returns false): stopping, sealing or checkpointing the machine then fails and leaves `CLEANUP_FAILED`, while a destroy settles it by ending the VM.

The retry and state rules exist and are unit tested with fakes (`host_grpc_machines.rs`, `host_grpc_machine_process.rs`). What is missing is the same states reached with a real QEMU and a real agent, through the public SDKs. Real runs reach them only by accident: the single real test relies on an unremovable directory.

## Goals / Non-Goals

**Goals:** Reach the three holes against a real host with the smallest mechanism; keep it impossible to enable by default or by a client.
**Non-Goals:** A general chaos framework; faults on the wire API, per-request or SDK-visible; faults in the workspace (non-machine) service; random or timed faults; faulting boot, networking, image, volume or snapshot paths; proving other sources of cleanup failure (filesystem obstacles keep their existing test).

## Decisions

**Gating: compile-time feature plus an explicit config section.** `nestlet-runtime` gets a Cargo feature `fault-injection`, not in `default` and not enabled by any other feature. The `faults` field of `System` always exists in the config type, so its presence is detectable: without the feature, `Config::validate_host` fails with `fault injection is not compiled into this host` and the host exits before binding the socket; with it, the host prints a one-line warning to stderr at start. Rationale: a runtime-only switch (env var, flag) would put the decorators in every production binary and make "never in production" a policy; a feature makes it a property of the artifact. The refusal on the production binary is tested, so a config meant for the fault host cannot silently run against a normal one. No extra unsafe flag: whoever writes the host config already controls the host, and the section's presence is itself the explicit opt-in. A client cannot enable faults; there is no RPC, metadata or capability for it. The host does not advertise fault support in `NegotiateCapabilities`, so no SDK sees a difference.

**Placement: `system.faults`.** Both runners already forward `setup.system` into the host config's `system` section (TypeScript `hostConfig(..., system)`, Go `HostConfig.System`), so neither runner nor the public SDK needs a new field to carry it.

**Fault points** (all optional; a missing key is no fault):

```json
"faults": {
  "shutdown_timeout_ms": 1500,
  "qemu_terminate": {"mode": "ignore" | "delay", "delay_ms": 5000, "times": 1, "machine_name": "a"},
  "guest_stop":     {"mode": "unconfirmed", "times": 1, "machine_name": "a"},
  "cleanup":        {"step": "processes" | "instance_stop", "mode": "fail" | "delay", "delay_ms": 3000, "times": 1, "machine_name": "a"}
}
```

- `qemu_terminate` wraps the backend's `Machine`. `ignore` makes `terminate` return success without signalling the VM; the real QEMU keeps running, `exited` reports the truth, and the existing shutdown timeout turns it into a cleanup failure. `delay` signals the VM only after `delay_ms` (a short helper thread calls the wrapped `terminate`), covering a VM that dies after the host's wait elapsed: the first attempt fails while the VM is still alive, and a later attempt finds it gone. The VM is never killed by the fault itself, only late or on retry.
- `guest_stop` wraps the machine's `ProcessHost`: `stop` returns `false` without asking the guest, which is the existing "uncertain, not alive" meaning. The process and the guest are left to the real agent.
- `cleanup` wraps `Instance::stop` (step `instance_stop`) and `Procs::close_and_join` in destroy (step `processes`). `fail` returns an error before touching anything, so the step is idempotent and its retry is the real one; `delay` stalls the step while it holds the machine's resources lock, which is the window in which a concurrent delete, renewal, lease sweep or get races the cleanup. These two names are the only ones: they bracket the steps that today release a VM, files, address, volumes and the process streams. New names are added with a new real failure mode, not speculatively.
- `times` is counted per machine and per point; the fault fires for the first `times` occurrences and then the real code runs. Absent means every occurrence. `shutdown_timeout_ms` lowers the machine shutdown timeout (default 30 s) so an ignored terminate costs seconds in conformance runs; it is accepted only with the feature and stays inside `faults`; it is not a normal host option (owner decision).

**Per-machine trigger: optional `machine_name`.** Each fault point may carry `machine_name`; the fault applies only to machines whose `CreateMachineRequest.name` equals it, and `times` counts per matching machine. Absent, the fault applies to every machine of the host. This lets one host hold a faulty machine and a healthy one, and is decided by the owner. The name is the existing client-supplied machine name; nothing else is added to the API. A machine without a name never matches a filter.

**Observable host behavior** (specified in the delta spec). Under `qemu_terminate` ignore, delete returns the machine as `CLEANUP_FAILED` with a non-empty `cleanup_failure`, the QEMU process and every resource remain, capacity is still counted; once `times` is spent, an explicit delete, the lease sweep or an owner-loss reclaim reaches `DESTROYED` with no QEMU and an empty runtime directory. Under `guest_stop`, stop-type operations fail with the existing internal error and state `CLEANUP_FAILED` while the guest runs, and delete ends the VM and reaches `DESTROYED`. Under `cleanup` fail, the same retained-then-retried sequence as ignore; under `cleanup` delay, a concurrent delete or sweep neither runs cleanup twice nor reports success early, and every caller sees the same final state. Reasons and states are the existing ones; no new wire value is introduced.

**Conformance.** Scenario vocabulary gains the fixture `fault_host` and the `setup.system.faults` object (schema and checker updated). The TypeScript and Go real runners provide the fixture when `NESTLET_FAULT_HOST_BIN` is set and then launch that binary for the scenario instead of `NESTLET_HOST_BIN`; otherwise the scenario is skipped naming the fixture, as for `oci_archive`. Scenarios are `host: ["real"]` and assert only what an SDK can observe: machine state, `cleanupFailure`, capacity (`max_machines: 1` makes a second start `resource_exhausted` while retained), retry outcomes and lease expiry. That the QEMU process is gone or alive is asserted in the Rust real tests, which can see the process table; SDK runners do not.

**Rust real tests.** Real-QEMU tests (`#[ignore]`, like the existing ones) are compiled with `--features fault-injection` and reuse `launch_with`, adding the `faults` section to the config they write. A test checks the process table for the VM, the runtime directory and the state through gRPC. A default-feature test asserts that a config with `faults` is refused.

**Rig.** `nestlet-rig` builds the host twice when the real run includes fault scenarios (once without, once with `--features fault-injection`), syncs the fault binary to every node, including the SSH VM, exports `NESTLET_FAULT_HOST_BIN` for the runners there, and leaves the default host untouched. The fault scenarios therefore run on every node (owner decision). Each fault host is killed with its process group by the existing runner teardown, which also removes a QEMU the host deliberately failed to kill.

## Risks / Trade-offs

- **Injection shipping in production.** Mitigations: the feature is off by default and not reachable through another feature; the rig and any packaging build the default host for every non-fault scenario; production refuses the section at config load (tested); the fault build warns at start. Residual risk: someone builds with the feature and deploys it. A CI or rig check that the default host's config load refuses `faults` guards that artifact path.
- **Leaked QEMU.** An unlimited `ignore` leaves a VM the host will not kill. Runner teardown kills the process group; Rust tests must kill by recorded pid in `Drop`. A crash of the test harness can leak a VM, as other real tests can.
- **Fault code diverging from real failures.** Decorators fail before or around real calls and keep the real code in the loop; they prove the host's reaction, not that QEMU never really hangs. The real kill-failure modes (uninterruptible sleep, a hung QMP) stay unreproduced.
- **Slower rig.** Each scenario boots a VM and waits for the lowered shutdown timeout plus a lease grace; the set stays at the handful of scenarios in the tasks.
- **Two host binaries in the rig** add build time and one more thing to keep in sync; accepted over making the production binary configurable.

## Migration Plan

Additive: no config or API of a host without the section changes. Land the feature and decorators first, then tests and scenarios, then the rig. Rollback is removing the feature, the scenarios and the fixture; nothing persistent is written.

## Decided by the owner

- Gate: Cargo feature plus a separate fault binary, as above.
- `machine_name` filter exists now, per fault point.
- `shutdown_timeout_ms` stays inside `faults` and is not a normal host option.
- The rig runs fault scenarios on every node, including the SSH VM, so the fault binary is synced to remote nodes.
