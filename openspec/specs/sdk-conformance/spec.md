# sdk-conformance Specification

## Purpose

Prove that SDKs in different languages behave the same by running one set of scenarios, expressed as data, against the same host.

## Requirements

### Requirement: Scenarios as data
Conformance scenarios SHALL be stored as language-neutral documents giving the setup, the calls, and the expected observable results including error reasons. Each scenario SHALL reference the requirement and scenario of the OpenSpec capability it verifies.

#### Scenario: Traceability
- **WHEN** a scenario document is read
- **THEN** it names the OpenSpec scenario it verifies

### Requirement: Every SDK runs every applicable scenario
Each SDK SHALL ship a runner for the scenario format. A scenario that needs a capability the host lacks SHALL be skipped with the reason reported, never silently. A scenario that fails SHALL fail the SDK's verification.

#### Scenario: Skipped for capability
- **WHEN** the host does not report a required capability
- **THEN** the run lists the scenario as skipped with that capability named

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
