## ADDED Requirements

### Requirement: Explicit network mode for foreground attachment

The host SHALL accept an additive network opt-in on Attach and acknowledge it only after successful network-enabled workspace startup. It SHALL use the existing guest-networking capability without adding forwarding listeners. Attach requests omitting the opt-in SHALL remain disconnected. Network setup failure SHALL be reported and shall trigger owned cleanup.

#### Scenario: An existing attachment caller omits the option
- **WHEN** an existing client sends a valid Attach start without the network opt-in
- **THEN** the host starts a disconnected workspace without changing existing wire behavior

#### Scenario: An attached workspace requests a network
- **WHEN** an authorized client opts in and guest network setup succeeds
- **THEN** the workspace uses user-mode networking and the host acknowledges the mode without publishing any TCP endpoint

#### Scenario: Network setup is unavailable
- **WHEN** the opted-in guest cannot complete required network initialization
- **THEN** the host reports startup failure and attempts cleanup without claiming network readiness
