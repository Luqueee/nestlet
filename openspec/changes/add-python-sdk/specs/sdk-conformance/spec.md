# Spec Delta

## MODIFIED Requirements

### Requirement: Real and fake hosts
Applicable language-neutral scenarios SHALL run in every SDK against a fake external host for fast checks, a real external host for scenarios needing QEMU or network, and a real embedded runtime for embedded execution. A claim of conformance SHALL state the execution mode and each passed, failed or skipped scenario; embedded capability or lifecycle skips SHALL name the reason and SHALL NOT be counted as passes.

#### Scenario: Report
- **WHEN** a conformance run completes for an SDK
- **THEN** the report distinguishes fake external, real external and embedded execution and identifies each scenario's result and any skip reason

#### Scenario: Real embedded machine
- **WHEN** embedded conformance runs on a supported Linux x86-64 KVM machine with no installed Nestlet daemon or host tools
- **THEN** every SDK starts a real VM using its packaged runtime, executes a command and verifies cleanup and ephemeral state

#### Scenario: Consistent SDK behavior
- **WHEN** each supported SDK runs the same applicable scenario against embedded and explicitly selected external-host execution
- **THEN** results and error reasons follow the same contract and any mode-specific limitation is reported rather than silently skipped
