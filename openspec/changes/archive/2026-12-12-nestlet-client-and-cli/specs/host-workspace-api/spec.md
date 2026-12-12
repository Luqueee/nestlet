## ADDED Requirements

### Requirement: Local host inventory

The host SHALL return a bounded snapshot of its active workspace IDs, image IDs and states over its existing owner-only Unix socket. It SHALL omit released records and sensitive inputs.

#### Scenario: An idle host answers inventory
- **WHEN** an authorized client lists a reachable host with no active workspaces
- **THEN** the host returns an empty inventory successfully

### Requirement: Workspace command attachment

The host SHALL support foreground command execution with streaming output and optional input and terminal attachment, without requiring an HTTP forwarding port. Attachment SHALL be scoped to an owned workspace and SHALL propagate completion and cancellation without changing existing unary lease calls.

#### Scenario: Existing workspace service client
- **WHEN** a client invokes the existing Start, Inspect, Renew and Release RPCs for a forwarded HTTP workload
- **THEN** the host preserves the existing request and lifecycle behavior

#### Scenario: Attachment connection is lost
- **WHEN** a foreground client disconnects before guest completion is confirmed
- **THEN** the host initiates cleanup under its lease contract and does not report a fabricated exit code
