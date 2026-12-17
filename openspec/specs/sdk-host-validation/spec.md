# sdk-host-validation Specification

## Purpose

Keep one owner for the validation of machine requests so that SDKs and host cannot disagree.

## Requirements

### Requirement: The host owns request validation
The host SHALL validate every machine request itself and return a structured error reason. An SDK SHALL NOT refuse a request that the host accepts, and SHALL NOT repeat a rule the host enforces, except to avoid sending a payload larger than a limit the host reported.

#### Scenario: A rule the host enforces is violated
- **WHEN** a caller supplies a request that violates a host rule
- **THEN** the SDK sends it and surfaces the host's reason and metadata
- **AND** both SDKs report the same reason for the same request

#### Scenario: A value the host accepts
- **WHEN** a caller supplies `timeout_ms = 0` for a build or leaves a machine `name` empty
- **THEN** both SDKs send it and the host applies its default or creates an unnamed machine

#### Scenario: A payload above a reported limit
- **WHEN** a file or archive is larger than the limit the host reported
- **THEN** the SDK may refuse it before sending with the same reason the host would return

### Requirement: SDKs keep language ergonomics
SDKs SHALL provide builders, typed errors, handles, size parsing and transport management without redefining host policy.

#### Scenario: Ergonomic parsing
- **WHEN** a caller gives a size such as `"2GB"`
- **THEN** the SDK converts it to the host's unit and the host validates the result
