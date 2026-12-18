## REMOVED Requirements

### Requirement: Existing offline workspaces unaffected
**Reason**: It protects workspace leases and v1 wire messages, which no longer exist.
**Migration**: Nothing to migrate; the negotiation and isolation of image operations are stated by the added requirement.

## ADDED Requirements

### Requirement: Image operations are negotiated and isolated
Image operations SHALL be separate operations negotiated by capability, and a host without them SHALL answer unsupported and keep serving its other operations. Builds and catalog operations SHALL NOT start, alter or delay running machines beyond bounded resource contention reported by the host.

#### Scenario: Host without image operations
- **WHEN** a client calls an image operation on a host that does not advertise it
- **THEN** the call fails with an unsupported-capability error and existing operations continue

#### Scenario: Build during running machine
- **WHEN** a build runs while machines are active
- **THEN** the machines keep their network and filesystem unchanged
