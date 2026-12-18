# sdk-generation Specification

## Purpose

Define what is generated for each language, what stays hand-written, and how generated output is kept honest.

## Requirements

### Requirement: Minimal hand-written layer
A language SDK SHALL hand-write transport and connection, host process launching, cancellation and timeout mapping, packaging, operations, builders, plans, capability checks and documented idiom adapters. Behavior the API description or the host can own SHALL NOT be reimplemented in an SDK.

#### Scenario: Lease handling
- **WHEN** a language SDK is added
- **THEN** it needs no timer or renewal logic for machine leases

#### Scenario: Request validation stays on the host
- **WHEN** a hand-written operation sends a request the host would refuse
- **THEN** the SDK sends it and surfaces the host's reason instead of checking the rule locally

### Requirement: Generated output is reproducible and not hand-edited
Generated files SHALL be committed, marked as generated, and reproducible byte for byte from the description. A check SHALL fail when regeneration differs from the committed output or when a generated file was edited.

#### Scenario: Drift
- **WHEN** a description change is committed without regenerated output
- **THEN** the drift check fails and names the stale files

### Requirement: Public API continuity
Introducing generation for TypeScript SHALL NOT change its public API or behavior: the existing unit tests pass unchanged against the generated code before any behavior is moved to the host.

#### Scenario: Equivalence step
- **WHEN** the TypeScript SDK is switched to generated code
- **THEN** every existing unit test passes without edits to the tests

### Requirement: Generated models and reason tables
For each supported language the generator SHALL produce the models of the API description with their wire converters, the language's type aliases for those models where the SDK re-exports them, and the tables of error reasons. Operations, builders, plans and resource handles SHALL NOT be generated.

#### Scenario: Model from description
- **WHEN** a message in the API description is annotated as a model
- **THEN** each SDK gets that model and its converter from the generator, and regenerating from the same description reproduces them byte for byte
