## ADDED Requirements

### Requirement: Host-controlled system statistics for foreground sessions

A shared local host SHALL allow its operator to opt in to an isolated guest system-statistics view for foreground attachments. This setting SHALL default off, SHALL NOT be settable by guest argv or environment, and SHALL NOT affect unary workspaces or networking. If the setting is enabled and the guest cannot provide the requested view, the host SHALL report startup failure and release the owned workspace instead of silently falling back.

#### Scenario: Opted-in Debian installation
- **WHEN** a local operator enables the setting and attaches to a compatible guest
- **THEN** the foreground process receives the isolated guest system-statistics view

#### Scenario: Default or unary workspace
- **WHEN** the setting is omitted, or the workspace is not created by a foreground attachment
- **THEN** the current restricted process-only procfs remains in effect

#### Scenario: Incompatible guest
- **WHEN** the operator enables the view and the guest cannot provide it
- **THEN** the foreground command does not start and the host attempts cleanup
