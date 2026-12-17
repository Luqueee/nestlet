# backend-conformance Specification

## Purpose

Define the shared evidence a VM backend must provide before it is considered supported: which behaviors are checked identically for every backend, how capability-gated checks are skipped and reported, and what default verification covers without hardware virtualization.

## Requirements

### Requirement: Shared cases for every backend
Backend-neutral behavior SHALL be verified by case definitions that run unchanged against every registered backend. A backend SHALL be treated as supported only when it passes every lifecycle case and every guest case whose required capabilities it declares.

#### Scenario: A backend is registered
- **WHEN** a new backend is added to the registered set
- **THEN** the same lifecycle and guest cases run against it without copying or editing them

#### Scenario: Behavior specific to one backend
- **WHEN** a check depends on a single backend's command line or host tools
- **THEN** it lives outside the shared cases and is not required of other backends

### Requirement: Capability-gated skips are honest
A case SHALL declare the capabilities it requires and SHALL be skipped only when the backend does not declare one. Every skip SHALL be reported with the case and the missing capability. A case whose capabilities the backend declares SHALL run and pass, or the suite fails.

#### Scenario: Capability not declared
- **WHEN** a backend does not declare host forwarding
- **THEN** forwarding cases are reported as skipped for that capability and the suite can still pass

#### Scenario: Declared capability not exercised
- **WHEN** a backend declares a capability and a case requiring it is skipped, missing or fails
- **THEN** the suite fails and names the case

### Requirement: Lifecycle cases run without virtualization hardware
The default workspace test command SHALL run the lifecycle cases against a backend that needs no hardware virtualization, no fixture and no guest agent. They SHALL cover readiness, premature exit, invalid readiness, bounded stop, truthful cleanup after a stop that cannot be confirmed, concurrent instance isolation and rejection of unsupported configurations before any resource exists.

#### Scenario: Default test run
- **WHEN** the default workspace tests run on a host without KVM
- **THEN** every lifecycle case runs and is reported

#### Scenario: Stop cannot be confirmed
- **WHEN** the test backend ignores termination
- **THEN** stop reports the failed stage, does not report cleanup as successful, and the suite verifies that

### Requirement: Guest cases are explicit opt-in
Guest cases that need a real backend, a guest fixture or host tools SHALL NOT run in the default test command. Their results SHALL identify the backend, host configuration and fixture used, and SHALL NOT be reported as evidence for any other backend or platform.

#### Scenario: Guest tier not requested
- **WHEN** the default workspace tests run
- **THEN** no guest case boots a VM and the output does not claim guest behavior was verified

#### Scenario: Guest tier on one backend
- **WHEN** the guest cases pass on QEMU/KVM on Linux x86-64
- **THEN** the documented evidence names that backend and host and makes no claim for any other
