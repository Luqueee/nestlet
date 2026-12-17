# Proposal

## Why

The cleanup paths of machines (explicit delete, lease expiry, loss of the owner stream) are only partly proven against a real host. `converge-workspaces-on-machines` records this as open in tasks 2.9, 3.2 and 3.3: the one real-QEMU cleanup-failure test (`real_qemu_machine_cleanup_failure_is_retained_then_retried`) blocks removal with a read-only parent directory. Three cases are exercised only by guest-simulated Rust tests with fake backends and fake guests, and by neither SDK's real conformance run:

1. a QEMU process that does not die when the host terminates it, or takes long to die;
2. a guest process whose termination the agent never confirms;
3. a cleanup step that fails during delete, lease expiry or owner loss, and is retried.

A real QEMU cannot be made to ignore `kill`, and a real agent confirms every stop, so no test input produces these states. The workspace path cannot be retired while the machine path's cleanup contract is unproven on a real host.

## What Changes

- Add an opt-in Cargo feature `fault-injection` to `nestlet-runtime`. Only a host built with it accepts a `faults` object inside the host config's `system` section; every other build refuses a config that contains one and does not start.
- Define three fault points: `qemu_terminate` (ignore or delay the host's termination request to the real VM process), `guest_stop` (the guest's answer to a process stop is treated as unconfirmed) and `cleanup` (a named cleanup step fails or stalls). Each fires for a configured number of occurrences per machine, then stops, so the host's retry can succeed, and may be limited to machines of one name so a healthy machine can share the host.
- Faults are injected by decorators at existing seams (the VMM backend's `Machine`, the guest `ProcessHost`, the instance's `stop`). No wire API, no proto field and no SDK change.
- Extend the conformance vocabulary: scenario fixture `fault_host` (a host binary built with the feature, named by `NESTLET_FAULT_HOST_BIN`, synced to every rig node) and `setup.system.faults`. A runner without the fixture skips the scenario naming it.
- Add real-QEMU Rust tests and `faults.*` conformance scenarios, run by both SDKs, and make the rig build and provide the fault host.
- Update tasks 2.9, 3.2 and 3.3 of `converge-workspaces-on-machines` with the new evidence.

## Capabilities

### New Capabilities

- `host-fault-injection`: gating of test-only fault injection in the host, the fault points, what the host observably does under each, and how conformance scenarios declare them.

### Modified Capabilities

- None. Production host behavior with no `faults` section is unchanged.

## Impact

Affects `nestlet-runtime` (feature, config parsing, decorators), `api/conformance` (schema, README, scenarios, checker), the TypeScript and Go real conformance runners, `nestlet-rig` (build and pass the fault host) and the convergence change's task notes. The new feature adds code that can make a host misbehave on purpose; it is never built into the binaries the rig, packaging or users run by default. The rig's real run grows by the scenarios' wall time (each fault scenario boots a real VM and waits for at most the lowered shutdown timeout and one lease grace).
