# guest-control Specification

## Purpose

Define when a guest control session can execute commands, which guest and workspace features the runtime can rely on, and how incompatible or unavailable features fail without launching workloads.

## Requirements

### Requirement: Transport readiness and control readiness are distinct
The runtime SHALL preserve the existing guest readiness and transport transition framing. A guest readiness message SHALL NOT establish that control is usable. Before exposing a control-enabled workspace, the runtime SHALL complete a bounded negotiation on the successfully connected transport.

#### Scenario: Readiness-only guest
- **WHEN** a guest sends the expected readiness message but does not complete control negotiation
- **THEN** a lifecycle-only start can report readiness, but enabling control fails within its deadline and no workload is started

#### Scenario: Compatible session
- **WHEN** a guest completes v3 negotiation with the configured guest platform before the deadline
- **THEN** the runtime can enable control for that session without claiming network or application readiness

### Requirement: One guest control contract per connection
The host and agent SHALL use `nestlet.control.v3` for guest control. The agent SHALL report its protocol version, guest OS and architecture, and supported capabilities. The host SHALL negotiate once per connection and use that result for later requests without renegotiating, reconnecting, or downgrading.

#### Scenario: Multiple requests on one session
- **WHEN** a compatible v3 connection starts guest and workspace commands, attaches a foreground command, or stops an owned command
- **THEN** those operations use the same validated session without another negotiation

#### Scenario: Guest serves only v1 or v2
- **WHEN** a legacy guest completes transport framing but does not implement v3 negotiation
- **THEN** the host reports guest control incompatibility and does not send a legacy execution request

#### Scenario: Version or platform mismatch
- **WHEN** the guest reports an incompatible version, or a missing, invalid, or mismatched OS or architecture
- **THEN** control fails before any configuration or execution request is sent
- **AND** a managed acquisition attempts owned cleanup and does not publish a usable workspace

### Requirement: Execution roots are explicit
A guest command SHALL explicitly select the controlled guest filesystem or the attached workspace filesystem. An absent, unrecognized, or unsupported root SHALL fail without starting a process. A workspace command SHALL NOT fall back to execution in the controlled guest filesystem.

#### Scenario: Run the preparation helper
- **WHEN** OCI preparation requests the helper with the guest root and the image input is mounted separately
- **THEN** the agent starts the helper from the controlled guest, not from the unprepared workspace disk

#### Scenario: Run an explicit workspace command
- **WHEN** the host requests the workspace root with a compatible attached disk
- **THEN** the process uses that disk and observes the existing image defaults and explicit override rules

#### Scenario: Missing workspace context
- **WHEN** the runtime requests the workspace root but the disk or required context is not available
- **THEN** the start is reported as a failure and the same command is not attempted in the guest root

### Requirement: Capabilities gate guest control operations
The runtime SHALL reject requests for unsupported workspace execution, workspace proxy values, foreground I/O, foreground guest statistics, or workspace DNS before issuing the corresponding operation. Unknown optional capability values SHALL NOT satisfy a required feature. A failed operation SHALL NOT retry in a reduced mode.

#### Scenario: Foreground statistics not supported
- **WHEN** foreground guest statistics are requested and the guest supports foreground I/O but does not advertise statistics
- **THEN** the request fails explicitly without starting the foreground command

#### Scenario: Required workspace DNS not supported
- **WHEN** the workspace requires a resolver but the negotiated guest does not advertise workspace DNS support
- **THEN** managed startup fails and attempts owned cleanup without starting commands or claiming network readiness

#### Scenario: Workspace DNS is supported
- **WHEN** the workspace requires a resolver and the guest advertises workspace DNS support
- **THEN** the guest applies the existing resolver installation rules once before commands are allowed
- **AND** offline workspaces and the preparation guest do not receive that configuration

### Requirement: Process observation survives the wire cutover
The v3 service SHALL preserve existing process event order, byte streams, exit-code and signal distinctions, bounded termination and uncertain outcomes. Stop SHALL target the owned process identified on the current session, regardless of its execution root or foreground mode.

#### Scenario: Stop independently observed commands
- **WHEN** independent commands have started in the controlled guest and its workspace and the caller stops one
- **THEN** only the named command is stopped and the other remains independently observable

#### Scenario: Control is lost after a command starts
- **WHEN** an active session loses its control channel before confirmation of exit or stop
- **THEN** observation reports uncertainty and does not fabricate a successful stop, exit status, or complete output

### Requirement: Negotiation reports the guest platform
The negotiated platform SHALL identify the guest operating system and architecture, including macOS (`macos`/`aarch64`). The runtime SHALL reject a negotiated platform that differs from the platform the backend declared for the workspace, and SHALL reject an operating system it does not know, before any command is issued.

#### Scenario: macOS guest negotiates macOS
- **WHEN** a macOS guest completes negotiation on a workspace whose platform is macOS aarch64
- **THEN** the runtime accepts the control session and uses only the capabilities the guest advertised

#### Scenario: Platform mismatch
- **WHEN** the negotiated platform differs from the workspace platform
- **THEN** startup fails without issuing commands and attempts owned cleanup

### Requirement: Guest-root-only guests
For a guest that does not advertise workspace execution, the runtime SHALL accept only guest-root execution. A request for the workspace root SHALL fail before reaching the guest and SHALL NOT fall back to the guest root.

#### Scenario: Workspace root on a guest-root-only guest
- **WHEN** the workspace root is requested and the guest does not advertise workspace execution
- **THEN** the request fails explicitly and no process is started
