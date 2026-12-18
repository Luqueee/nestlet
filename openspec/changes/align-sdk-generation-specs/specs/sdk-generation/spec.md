## REMOVED Requirements

### Requirement: Generated surface
**Reason**: The generator no longer emits builders, handles, validators, capability gating or retry wrappers (`retire-nestlet-codegen`).
**Migration**: Those are hand-written in each SDK; see "Generated models and reason tables" and "Minimal hand-written layer".

## ADDED Requirements

### Requirement: Generated models and reason tables
For each supported language the generator SHALL produce the models of the API description with their wire converters, the language's type aliases for those models where the SDK re-exports them, and the tables of error reasons. Operations, builders, plans and resource handles SHALL NOT be generated.

#### Scenario: Model from description
- **WHEN** a message in the API description is annotated as a model
- **THEN** each SDK gets that model and its converter from the generator, and regenerating from the same description reproduces them byte for byte

## MODIFIED Requirements

### Requirement: Minimal hand-written layer
A language SDK SHALL hand-write transport and connection, host process launching, cancellation and timeout mapping, packaging, operations, builders, plans, capability checks and documented idiom adapters. Behavior the API description or the host can own SHALL NOT be reimplemented in an SDK.

#### Scenario: Lease handling
- **WHEN** a language SDK is added
- **THEN** it needs no timer or renewal logic for machine leases

#### Scenario: Request validation stays on the host
- **WHEN** a hand-written operation sends a request the host would refuse
- **THEN** the SDK sends it and surfaces the host's reason instead of checking the rule locally
