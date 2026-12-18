# error-reasons Specification

## Purpose

Make every host failure identifiable by a stable code that SDKs map without parsing text.

## Requirements

### Requirement: Reason codes on the wire
Every failure the host reports SHALL carry a gRPC status, a stable reason code from a closed enumeration in the API description, and a structured detail map. SDKs SHALL derive error kinds from the reason code only.

#### Scenario: Volume in use
- **WHEN** a start fails because a volume is owned by another machine
- **THEN** the error carries the reason `volume_in_use` and the volume name in its details

### Requirement: Text is not a contract
Human-readable messages SHALL NOT be required to contain any particular words. Changing a message SHALL NOT change any SDK's error kind.

#### Scenario: Message reworded
- **WHEN** the message of a failure is rewritten and its reason is unchanged
- **THEN** every SDK still reports the same kind

### Requirement: No secrets in details
Details SHALL NOT contain guest output, credentials or host paths outside the operation's own names.

#### Scenario: Registry failure
- **WHEN** a pull fails with an authorization error
- **THEN** the details name the registry and never a token
