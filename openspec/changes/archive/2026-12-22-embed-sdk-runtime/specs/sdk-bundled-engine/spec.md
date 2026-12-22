## REMOVED Requirements

### Requirement: SDKs use the engine last
**Reason**: Default SDK execution is embedded in the application and must not select an older daemon automatically.
**Migration**: Use the embedded runtime by default; explicitly select an external host when desired. The standalone host engine remains available for external hosts.

### Requirement: TypeScript finds the engine in an npm package
**Reason**: The SDK needs a matched native binding and runtime assets, not an optional daemon-based engine selected last.
**Migration**: Publish and install matching embedded artifacts with the TypeScript SDK.

### Requirement: Go downloads the engine once and checks it first
**Reason**: A first-use download and persistent engine cache conflict with an embedded application and ephemeral runtime state.
**Migration**: Link the matching native runtime and include its assets in the Go application at build time.

## ADDED Requirements

### Requirement: SDKs use version-matched embedded artifacts
The TypeScript and Go SDKs SHALL resolve a matching Rust binding, QEMU and required helpers, firmware and guest assets from SDK installation/build artifacts without requiring `nestletd`, a system installation, a first-use engine download or a persistent runtime cache. An incompatible, missing or corrupt artifact SHALL be refused before VM startup. Existing standalone host-engine and third-party notice/source requirements remain applicable to the separately distributed external host engine.

#### Scenario: Offline embedded startup
- **WHEN** the SDK and its matched artifacts are installed, an image is explicitly available and the network is unavailable
- **THEN** the embedded runtime can start the image without downloading or installing a daemon

#### Scenario: Go application deployment
- **WHEN** a Go application is built with its embedded SDK and deployed without a Go toolchain or Nestlet installation
- **THEN** its included matching runtime artifacts are available without downloading them on first use

#### Scenario: Artifact mismatch
- **WHEN** an embedded runtime or guest asset does not match the SDK's expected version, architecture or digest
- **THEN** startup fails without executing the mismatched artifact or contacting a system host
