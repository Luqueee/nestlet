## REMOVED Requirements

### Requirement: Annotations describe behavior, not syntax
**Reason**: Method, builder, plan, capability and retry annotations were removed from the API description (`retire-nestlet-codegen` 2.3).
**Migration**: Capability checks are hand-written in each SDK and enforced by the host; see "Annotations describe models and errors".

## ADDED Requirements

### Requirement: Annotations describe models and errors
The annotation vocabulary SHALL cover models and the messages they extend, field naming and representation, validation applied when a model is read, resource handles, and error kinds. Each annotation SHALL have exactly one meaning independent of target language.

#### Scenario: Required model field
- **WHEN** a model field is annotated as required
- **THEN** every SDK rejects a host reply that omits it, in the same way
