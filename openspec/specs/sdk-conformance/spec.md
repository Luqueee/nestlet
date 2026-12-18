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
Scenarios SHALL run against a fake host for fast checks and against a real host for the scenarios that need QEMU, a network or a registry. A claim of conformance SHALL state which host kind ran.

#### Scenario: Report
- **WHEN** a run completes
- **THEN** its report states, per scenario, passed, failed or skipped and the host kind
