## ADDED Requirements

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
