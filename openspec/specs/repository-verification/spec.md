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

### Requirement: Real-guest fixtures build in a fixed environment
The guest `/init` of the readiness fixture SHALL be built in a build environment fixed by an immutable digest, and the build SHALL record that digest and the tool versions with the fixture. The fixture's kernel and disk pins SHALL remain verified.

#### Scenario: Build on a different host
- **WHEN** the fixture is built on hosts with different compilers or C libraries
- **THEN** the `/init` comes from the same fixed environment and does not depend on the host toolchain

#### Scenario: Provenance recorded
- **WHEN** a fixture build completes
- **THEN** its output records the builder digest and tool versions beside the checksums

### Requirement: Real-guest fixtures boot on a baseline CPU
The fixture build SHALL fail unless the built guest reaches readiness on a baseline x86-64 CPU model without accelerator-specific features.

#### Scenario: Init needs an unavailable instruction set
- **WHEN** the built `/init` executes an instruction the baseline CPU lacks
- **THEN** the build fails and reports that the guest did not reach readiness

#### Scenario: Portable init
- **WHEN** the built guest sends the readiness message on the baseline CPU model
- **THEN** the portability check passes and the report names the CPU model used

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

### Requirement: Native platforms are checked in pull requests
Every pull request that changes Rust code, a helper or the toolchain SHALL compile the workspace, run its lints and run the tests that need no guest on macOS aarch64 and Windows x86-64, with the toolchain pinned for Linux. A failure there SHALL block the change like one on Linux.

#### Scenario: Unix-only code
- **WHEN** a pull request adds code to a shared module that does not compile on Windows
- **THEN** the Windows job fails and names the file

#### Scenario: Test that cannot run on a platform
- **WHEN** a test needs a Linux feature
- **THEN** it is left out of the other builds by its platform condition, and does not report success without running

### Requirement: Evidence for real guests on macOS and Windows
A release SHALL NOT be described as supporting macOS or Windows until the scenarios of `macos-host` or `windows-host` were run on real guests with the programs of a release archive. The record SHALL give the commit, the system version, the hardware or runner, each scenario and its result, and the scenarios that were not run.

#### Scenario: Only compiled
- **WHEN** a platform compiles and passes its tests without guests, but nobody ran real guests on it
- **THEN** the documentation does not list it as supported

#### Scenario: A scenario was not run
- **WHEN** the record of a platform lacks a scenario of its host capability
- **THEN** the record names it as not run, and the documentation does not claim it
