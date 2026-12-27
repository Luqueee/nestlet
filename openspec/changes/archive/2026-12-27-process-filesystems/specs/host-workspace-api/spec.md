## MODIFIED Requirements

### Requirement: Host-controlled system statistics for image machines
A shared local host SHALL allow its operator to opt in (`foreground_guest_statistics`) to an isolated view for the command of an image machine. This setting SHALL default off, SHALL NOT be settable by guest argv or environment, and SHALL NOT enable network access. If the setting is enabled and the guest cannot provide the requested view, the host SHALL refuse the run instead of silently falling back.

#### Scenario: Opted-in compatible guest
- **WHEN** a local operator enables the setting and an image machine runs on a compatible guest
- **THEN** its command receives the isolated view

#### Scenario: Setting omitted
- **WHEN** the setting is omitted
- **THEN** the command runs without the PID namespace and reads guest statistics from a read-only procfs

#### Scenario: Incompatible guest
- **WHEN** the operator enables the view and the guest cannot provide it
- **THEN** the command does not start and the host attempts cleanup
