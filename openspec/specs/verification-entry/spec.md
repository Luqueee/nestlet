# verification-entry Specification

## Purpose

Provide a discoverable verification entry point for local checks and opt-in real-host conformance.

## Requirements

### Requirement: Explicit real conformance entry point
The verification script SHALL provide an explicit mode that invokes `nestlet-rig run`, forwards all supplied rig arguments unchanged and returns the rig's exit status. It SHALL NOT run real conformance by default.

#### Scenario: Real conformance with options
- **WHEN** a caller selects real conformance and supplies rig options
- **THEN** the script passes those options unchanged to `nestlet-rig run`
- **AND** returns its exit status

#### Scenario: A real conformance run fails or is incomplete
- **WHEN** the rig returns status 1 or 2
- **THEN** the script returns that same status and does not report success

#### Scenario: Existing verification
- **WHEN** a caller invokes local or integration verification
- **THEN** the existing checks and human-review restrictions remain unchanged
- **AND** no real conformance run is started
