## ADDED Requirements

### Requirement: Real VM verification is explicitly runnable
The repository SHALL provide a documented, manually dispatched verification path for the real Linux x86-64 QEMU/KVM backend. It SHALL exercise the existing real-guest readiness, control, lifecycle, networking and OCI integration cases with their required fixtures, without adding the workload to pull-request checks. The workflow SHALL run only a trusted main-branch revision on a dedicated isolated runner.

#### Scenario: Real VM suite succeeds
- **WHEN** an authorized operator dispatches verification of main on a suitably provisioned runner
- **THEN** the workflow executes the documented real-guest cases and reports their results and tested revision

#### Scenario: Required fixture or KVM is unavailable
- **WHEN** a required fixture, tool, privilege or KVM capability is missing
- **THEN** verification fails with a diagnostic and does not report real-VM coverage as successful

#### Scenario: A requested case is skipped or fails
- **WHEN** a requested real-guest case is skipped, times out or fails
- **THEN** the verification run is unsuccessful and preserves diagnostics

#### Scenario: Pull request or untrusted ref
- **WHEN** a pull request is opened or a non-main ref is submitted to the workflow
- **THEN** no untrusted pull-request code executes on the dedicated runner

#### Scenario: No runner is available
- **WHEN** no matching runner is online
- **THEN** a queued or absent run is not represented as a successful verification
