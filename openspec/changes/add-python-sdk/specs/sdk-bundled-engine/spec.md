# Spec Delta

## MODIFIED Requirements

### Requirement: SDKs use version-matched embedded artifacts
Every SDK SHALL resolve a matching Rust binding, QEMU and required helpers, firmware and guest assets from SDK installation/build artifacts without requiring `nestletd`, a system installation, a first-use engine download or a persistent engine cache. An incompatible, missing or corrupt artifact SHALL be refused before VM startup. Existing standalone host-engine and third-party notice/source requirements remain applicable to the separately distributed external host engine.

#### Scenario: Offline embedded startup
- **WHEN** the SDK and its matched artifacts are installed, an image is available in the data directory or explicitly loaded, and the network is unavailable
- **THEN** the embedded runtime can start the image without downloading or installing a daemon

#### Scenario: Go application deployment
- **WHEN** a Go application is built with its embedded SDK and deployed without a Go toolchain or Nestlet installation
- **THEN** its included matching runtime artifacts are available without downloading them on first use

#### Scenario: Python installation
- **WHEN** the Python package for Linux x86-64 is installed
- **THEN** it contains the engine of the pinned host release with its `NOTICE` and `SOURCES.txt`, and the runtime library of the same release

#### Scenario: Artifact mismatch
- **WHEN** an embedded runtime or guest asset does not match the SDK's expected version, architecture or digest
- **THEN** startup fails without executing the mismatched artifact or contacting a system host
