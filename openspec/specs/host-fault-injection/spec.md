# host-fault-injection Specification

## Purpose

Let real-host tests and both SDKs' conformance runners reach cleanup failure states that a real QEMU and a real agent do not produce on demand, without any way to enable them in production.

## Requirements

### Requirement: Fault injection is compiled only into an explicit test build
Fault injection SHALL be compiled into the host only when its `fault-injection` Cargo feature is enabled. The feature SHALL be disabled by default and SHALL NOT be enabled by another feature. A host built without it SHALL refuse a configuration containing `system.faults`, naming that fault injection is not compiled in, before it binds its socket.

#### Scenario: Production build refuses faults
- **WHEN** a host built without the feature is started with a configuration containing `system.faults`
- **THEN** it exits with an error and serves no socket

### Requirement: Faults act only when configured and never through the API
A host built with the feature SHALL act on faults only when `system.faults` is present, and SHALL announce that on start-up. Clients SHALL have no way to enable, see or select faults: no request field, metadata or capability SHALL change or reveal fault behavior.

#### Scenario: No faults without a section
- **WHEN** a host built with the feature is started with no `faults` section
- **THEN** it behaves as a host built without the feature

#### Scenario: Clients cannot enable faults
- **WHEN** a client of a host built with the feature calls any machine operation or negotiates capabilities
- **THEN** no request field, metadata or capability changes or reveals fault behavior

### Requirement: Fault points and their schedule
The `faults` section SHALL accept only `shutdown_timeout_ms`, `qemu_terminate`, `guest_stop` and `cleanup`, rejecting unknown keys, modes and steps at start-up. `shutdown_timeout_ms` SHALL replace the machine shutdown timeout.

#### Scenario: Invalid fault configuration
- **WHEN** the section holds an unknown key, mode or step
- **THEN** the host refuses to start naming it

### Requirement: Faults select machines by name
A fault point MAY carry `machine_name`, and SHALL then apply only to machines whose name equals it. Without it, the fault SHALL apply to every machine of the host. A machine without a name SHALL NOT match a filter.

#### Scenario: Fault on one machine only
- **WHEN** a fault names machine A and a host holds machines A and B
- **THEN** the fault affects A and leaves B unaffected, so B is deleted normally while A is retained

#### Scenario: No filter
- **WHEN** a fault has no `machine_name`
- **THEN** it applies to every machine of the host

### Requirement: Faults fire a bounded number of times
Each fault point SHALL accept `times`: it SHALL fire for its first `times` occurrences per matching machine and then leave the real behavior, or fire every time when `times` is absent.

#### Scenario: Faults end after their count
- **WHEN** a fault with `times` of 1 has fired once for a machine
- **THEN** the next occurrence for that machine runs the real code without a fault

### Requirement: Termination faults on the VM process
`qemu_terminate` SHALL have mode `ignore`, which makes the host's termination request not reach the VM process, or `delay`, which makes it reach the process only after `delay_ms`.

#### Scenario: Terminate ignored
- **WHEN** a delete is requested while the first termination request is ignored
- **THEN** the VM process is still running afterwards

#### Scenario: Terminate delayed
- **WHEN** termination is delayed for longer than the shutdown timeout
- **THEN** the VM process exits only after the delay

### Requirement: Host reaction to a VM that does not end
A cleanup that cannot confirm the VM ended within the shutdown timeout SHALL leave the machine `CLEANUP_FAILED` with a non-empty `cleanup_failure`, keep its resources and its place in the machine limit, and not report it destroyed. A later explicit delete, lease-expiry sweep or reclaim after loss of the owner stream SHALL reach `DESTROYED` once the VM has ended, with the machine's files removed.

#### Scenario: Terminate ignored then retried
- **WHEN** a delete is requested while the first termination request is ignored
- **THEN** the machine is `CLEANUP_FAILED` with a cleanup failure, its VM process and resources remain, and a new machine is refused while the limit is full
- **AND** a second delete reaches `DESTROYED`, no VM process remains and the runtime directory is empty

#### Scenario: Retry by lease expiry
- **WHEN** a lease machine's cleanup failed because termination was ignored
- **THEN** the host retries after another grace on its own and the machine reaches `DESTROYED`

#### Scenario: Retry after owner loss
- **WHEN** the owner stream of a machine is lost and the first termination is ignored
- **THEN** the machine is `CLEANUP_FAILED` after the grace and `DESTROYED` after the host's retry

#### Scenario: VM dies late
- **WHEN** termination is delayed beyond the shutdown timeout
- **THEN** the first cleanup reports `CLEANUP_FAILED`, and once the VM has exited a retry reaches `DESTROYED`

### Requirement: Unconfirmed guest process stop
With `guest_stop` mode `unconfirmed`, the host SHALL treat the guest's answer to a process stop as not confirmed without asking it. Operations that need the machine's processes confirmed ended SHALL fail with the internal error and leave the machine `CLEANUP_FAILED` with its guest running. A delete, which ends the VM, SHALL reach `DESTROYED`.

#### Scenario: Stop with an unconfirmed process
- **WHEN** a running machine has a workload and its stop is requested while the guest's confirmation is withheld
- **THEN** the call fails with the internal error, the machine is `CLEANUP_FAILED` and the VM keeps running

#### Scenario: Delete settles an unconfirmed process
- **WHEN** such a machine is deleted
- **THEN** the host ends the VM and the machine reaches `DESTROYED`

### Requirement: Failed cleanup step
With `cleanup` at step `processes` or `instance_stop` and mode `fail`, the step SHALL fail before releasing anything. The host SHALL report `CLEANUP_FAILED` with a cleanup failure, keep every resource, and complete the cleanup at the next explicit delete, lease-expiry sweep or owner-loss reclaim once the fault is spent.

#### Scenario: Step fails then succeeds
- **WHEN** the first `instance_stop` fails during a delete
- **THEN** the machine is `CLEANUP_FAILED` with its resources kept, and the next delete reaches `DESTROYED`

### Requirement: Stalled cleanup step
With `cleanup` mode `delay`, the step SHALL stall while holding the machine. Concurrent delete, renewal, get and expiry sweep SHALL NOT run a second cleanup, SHALL NOT report the machine destroyed before the step finishes, and SHALL all observe the same final state.

#### Scenario: Step stalls under concurrent callers
- **WHEN** `instance_stop` is delayed and a second delete, a get and an expiry sweep arrive during the stall
- **THEN** cleanup runs once, no caller sees `DESTROYED` before it ends, and all observe `DESTROYED` after

### Requirement: Conformance scenarios declare fault fixtures
A scenario that needs faults SHALL declare the fixture `fault_host` and its faults in `setup.system.faults`, SHALL run only on a real host, and SHALL assert only what an SDK observes: machine state, cleanup failure presence, limit accounting and retry results. Both language runners SHALL produce the same outcomes for it.

#### Scenario: Fixture available
- **WHEN** `NESTLET_FAULT_HOST_BIN` names a host built with the feature
- **THEN** a scenario declaring `fault_host` runs on that host with its faults and every other scenario runs on the default host

#### Scenario: Fixture missing
- **WHEN** the runner has no fault host, or the host is the fake one
- **THEN** the scenario is reported skipped naming `fault_host`, never passed
