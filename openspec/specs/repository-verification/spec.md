# repository-verification Specification

## Purpose

Provide reproducible repository checks and truthful CI results so contributors can assess changes against the Rust workspace, architecture policy, and OpenSpec contracts.

## Requirements

### Requirement: Reproducible Rust workspace checks
The repository SHALL define a minimal Rust workspace, a pinned toolchain and documented prerequisites and commands for formatting, compilation, linting, tests, and dependency-policy checks. Checks SHALL use the committed dependency resolution and pinned tool versions where applicable, cover the actual workspace, and return a non-success status on failure or missing prerequisites.

#### Scenario: Supported environment checks valid workspace
- **WHEN** a contributor runs the documented checks with the pinned tools, required prerequisites, and unchanged inputs
- **THEN** the checks produce reproducible pass or fail outcomes for the declared workspace scope

#### Scenario: Required tool or dependency is unavailable
- **WHEN** a required tool, dependency, or prerequisite cannot be obtained or used
- **THEN** the affected check fails with an actionable diagnostic instead of reporting success

#### Scenario: Workspace regression
- **WHEN** a workspace member fails formatting, compilation, linting, tests, or the applicable dependency policy
- **THEN** the corresponding check reports failure

### Requirement: OpenSpec validation and behavior changes
The repository SHALL document an OpenSpec-led workflow for behavior changes and provide a reproducible check that validates the relevant OpenSpec artifacts using the pinned or otherwise reproducibly selected CLI. The check SHALL report invalid artifacts and invocation or prerequisite failures as failures. OpenSpec validation SHALL NOT be represented as proof that implementation conforms to the specifications.

#### Scenario: Invalid change artifact
- **WHEN** a relevant OpenSpec artifact violates the applicable schema or validation rules
- **THEN** the OpenSpec check fails and identifies the validation problem

#### Scenario: Validation cannot run
- **WHEN** the selected OpenSpec CLI or required inputs are unavailable
- **THEN** the OpenSpec check fails instead of treating validation as passed

### Requirement: Truthful CI verification
CI SHALL run the documented required repository checks, including architecture policy and its tests and OpenSpec validation, on the declared change scope. CI SHALL report failures, missing prerequisites, cancelled or skipped required checks, and incomplete execution without presenting the required verification as passed. Its documented result SHALL distinguish verified checks from checks outside the job's scope and SHALL NOT claim compatibility or security properties not established by evidence.

#### Scenario: Required check fails
- **WHEN** any required check fails or cannot execute
- **THEN** the CI verification outcome is not successful and identifies the failing or unavailable check

#### Scenario: Required check is skipped or interrupted
- **WHEN** a required check is skipped, cancelled, or interrupted before completion
- **THEN** CI does not report the required verification as passed

#### Scenario: Platform is not exercised
- **WHEN** CI runs on only a subset of platforms or configurations
- **THEN** its result identifies the exercised scope and does not claim verification of the rest

### Requirement: Human review is not automated approval
The workflow SHALL require actual human review for architecture exceptions and SHALL distinguish approval from a file, passing local check, bot action, or CI result. Local checks SHALL validate exception structure and report review pending without claiming to verify identity or approval. No automated check SHALL create or infer human approval.

#### Scenario: Exception file without approval
- **WHEN** a change adds a structurally valid exception record without verifiable human approval
- **THEN** local checks report review pending and integration does not pass or mark the exception approved

### Requirement: Integration evidence for human review
Integration SHALL require verifiable evidence of actual human approval from the review platform when configured, and SHALL fail closed if the platform or evidence is unavailable or missing.

#### Scenario: Passing checks without review
- **WHEN** automated checks pass but a required human review has not occurred
- **THEN** the workflow does not represent that review as completed

### Requirement: Verification checks have regression coverage
The repository SHALL test its own policy and verification behavior with reproducible positive and negative cases, including a failing required check and an unavailable prerequisite. Test fixtures SHALL be isolated from the real workspace and SHALL verify observable exit outcomes and diagnostics. Simulated review evidence in fixtures SHALL NOT be represented as actual human approval.

#### Scenario: Valid verification fixture
- **WHEN** all required checks in a valid fixture complete successfully
- **THEN** the verification result is successful

#### Scenario: Failed or unavailable required check
- **WHEN** a fixture makes a required check fail or a required prerequisite unavailable
- **THEN** the verification result is unsuccessful and reports the cause
