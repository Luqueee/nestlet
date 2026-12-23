## ADDED Requirements

### Requirement: Preparation releases redundant data
Preparing a machine disk from an image SHALL reuse the image's stored layers instead of duplicating them, and SHALL release each intermediate file once no later step needs it. Reuse SHALL preserve layer verification and SHALL NOT let preparation modify a stored layer.

#### Scenario: Prepare a large image
- **WHEN** a host or embedded runtime prepares a disk from a pulled image
- **THEN** its storage holds one copy of each layer, and the packed preparation input is gone before the prepared disk is published

#### Scenario: Preparation fails
- **WHEN** preparation fails or is cancelled at any step
- **THEN** its intermediate files are released and the stored layers remain valid for another attempt
