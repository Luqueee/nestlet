# sdk-generation Specification

## Purpose

Define what is generated for each language, what stays hand-written, and how generated output is kept honest.

## Requirements

### Requirement: Generated surface
For each supported language the generator SHALL produce the public types, builders, resource handle types with their methods, validators, error enumeration and details, capability gating, retry wrappers for idempotent methods, and the tables of errors and options used in documentation.

#### Scenario: Builder from description
- **WHEN** a start request field is annotated as a builder field with a default and a unit
- **THEN** the generated builder exposes it with that default and accepts the unit in the language's idiom

### Requirement: Minimal hand-written layer
A language SDK SHALL hand-write only transport and connection, host process launching, cancellation and timeout mapping, packaging, and documented idiom adapters. Behavior the API description or the host can own SHALL NOT be reimplemented in an SDK.

#### Scenario: Lease handling
- **WHEN** a language SDK is added
- **THEN** it needs no timer or renewal logic for machine leases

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
