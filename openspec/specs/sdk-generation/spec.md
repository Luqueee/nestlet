# sdk-generation Specification

## Purpose

Define what is generated for each language, what stays hand-written, and how generated output is kept honest.

## Requirements

### Requirement: Minimal hand-written layer
A language SDK SHALL hand-write its idiomatic operations, builders, plans, connection and packaging adapters, cancellation and timeout mapping, capability checks and required native or external transport glue. Embedded adapters SHALL call the shared versioned C ABI; external adapters SHALL preserve host transport and authorization. Behavior the canonical API description, shared Rust application logic or external host can own SHALL NOT be reimplemented independently in an SDK.

#### Scenario: Lease handling
- **WHEN** a language SDK is added
- **THEN** it needs no timer or renewal logic for machine leases

#### Scenario: Request validation stays on the host
- **WHEN** a handwritten operation sends a request the external host or embedded runtime would refuse
- **THEN** the SDK surfaces the same reason instead of independently reimplementing the rule

#### Scenario: A future language adapter
- **WHEN** another SDK implements embedded access
- **THEN** it can use the shared native contract and generated models and errors without reimplementing machine lifecycle, runtime validation or cleanup rules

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
For each supported language the generator SHALL produce the models of the canonical API description with converters, the language's type aliases for those models where the SDK re-exports them, and error-reason tables. Embedded and external paths SHALL share these definitions. Operations, builders, plans and resource handles SHALL NOT be generated. Any additional generated binding metadata SHALL be reproducible and justified by eliminating actual duplication.

#### Scenario: Model from description
- **WHEN** a message in the API description is annotated as a model
- **THEN** each SDK gets that model and its converter from the generator and regenerating from the same description reproduces them byte for byte

#### Scenario: One error reason across execution modes
- **WHEN** the embedded runtime and an external host return the same defined error reason
- **THEN** each SDK maps it consistently using its generated reason definitions
