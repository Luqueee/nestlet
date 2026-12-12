# Spec Delta

## MODIFIED Requirements

### Requirement: Workspace DNS fallback
When backend user-mode networking and a workspace disk are enabled, the runtime SHALL initialize the resolver the backend declares for its guest network once through a capable agent before allowing Nestlet process starts. An older agent SHALL NOT silently ignore an enabled fallback.

#### Scenario: Missing resolver on a networked workspace
- **WHEN** a networked workspace is initialized and its image has no `/etc/resolv.conf`
- **THEN** the agent creates a private resolver file with the backend-declared guest-reachable DNS address before allowing Nestlet processes to start

#### Scenario: Disconnected workspace
- **WHEN** networking is disabled
- **THEN** the agent does not create a resolver fallback or enable networking

#### Scenario: Workload removes the resolver
- **WHEN** a workload changes or removes the resolver after initialization
- **THEN** later process starts do not recreate or overwrite it

#### Scenario: Trusted-guest condition and exported overlay
- **WHEN** initialization runs in a trusted guest where no other actor moves the rootfs, resolved `/etc` or their ancestors
- **THEN** the guarantee applies, and an exported overlay MAY include the resulting file without establishing DNS or network availability
