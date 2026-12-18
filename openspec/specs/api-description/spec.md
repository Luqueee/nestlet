# api-description Specification

## Purpose

One machine-readable description of the host API from which SDKs, documentation and conformance harnesses are produced, so no language reads prose to learn the contract.

## Requirements

### Requirement: Single source of truth
The host API SHALL be described by protobuf service and message definitions plus Nestlet annotations kept in one directory. Every SDK, generated document and conformance harness SHALL derive from that directory and from nothing else. A fact an SDK needs that the description cannot express SHALL be added to the description's annotation vocabulary rather than written only in SDK code.

#### Scenario: A new field reaches every SDK
- **WHEN** a field is added to a request message with its annotations
- **THEN** regenerating produces the field in every generated SDK without hand edits outside the language layer

#### Scenario: Missing information
- **WHEN** a generator needs a fact that no annotation provides
- **THEN** generation fails naming the message and the missing annotation

### Requirement: Versioned description
The description SHALL carry an API version reported by the host during negotiation. A host SHALL refuse an SDK built from an incompatible major version with a distinguishable error.

#### Scenario: Incompatible SDK
- **WHEN** an SDK generated from another major API version connects
- **THEN** negotiation fails with a version error naming both versions

### Requirement: Annotations describe models and errors
The annotation vocabulary SHALL cover models and the messages they extend, field naming and representation, validation applied when a model is read, resource handles, and error kinds. Each annotation SHALL have exactly one meaning independent of target language.

#### Scenario: Required model field
- **WHEN** a model field is annotated as required
- **THEN** every SDK rejects a host reply that omits it, in the same way
