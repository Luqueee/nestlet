## MODIFIED Requirements

### Requirement: An SDK release requires its engine
An SDK release SHALL refuse publication unless version-matched embedded native bindings, tools, firmware and guest assets are built and verified for each claimed target. CI SHALL verify versions, architecture, digests, notices and source availability. First-use engine downloads and separately installed daemons SHALL NOT be required. Existing CI-only release and provenance requirements remain in force.

#### Scenario: Engine missing
- **WHEN** a release is missing a required native binding, tool, firmware or guest asset for a claimed target
- **THEN** the release fails before publishing

#### Scenario: Digest differs
- **WHEN** a packaged artifact has a different expected version, architecture or digest
- **THEN** the release fails before publishing

#### Scenario: Offline package verification
- **WHEN** CI installs the built SDK artifacts for the supported target and runs the embedded validation without network access
- **THEN** the runtime and its supplied artifacts are available without installing Nestlet or fetching an engine
