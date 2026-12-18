## MODIFIED Requirements

### Requirement: Active VM inventory

`nestlet ps` and `nestlet list` SHALL list the current user's active microVMs on their shared local CLI host, with machine ID, image and state, as tab-separated columns. Inventory SHALL NOT spawn a host process itself (a host held by systemd socket activation MAY start when the CLI connects), reveal arguments or environment, or include separate private hosts.

#### Scenario: Inspect from a second terminal
- **WHEN** a foreground run is active and the owner lists machines from another terminal
- **THEN** the listing contains that machine, with the image it was started from, while active and omits it after confirmed release

#### Scenario: Image shown by name
- **WHEN** a machine was started from `alpine:3.20`
- **THEN** its IMAGE column shows `alpine:3.20`, or the short digest (`sha256:` and 12 hex digits) when the host recorded no reference

#### Scenario: Host unavailable
- **WHEN** a configured host cannot be contacted or the inventory call fails
- **THEN** the CLI reports the failure and exits nonzero rather than displaying a successful empty inventory
