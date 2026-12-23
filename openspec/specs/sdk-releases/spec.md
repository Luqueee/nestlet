# sdk-releases Specification

## Purpose

Publish the TypeScript and Go SDKs together, at one version, only from CI: npm through trusted publishing with provenance, the Go module through its tag, never from a workstation and never reusing a version.

## Requirements

### Requirement: SDKs are published from CI
The TypeScript SDK SHALL be published to npm and the Python SDK to PyPI only by the `sdk-release` workflow, run by hand from `main`, through the trusted publishing of each registry with provenance and no stored token, after the gates of every SDK pass. After both registries accept the packages the workflow SHALL tag `sdks/typescript/v<version>`, `sdks/go/v<version>` and `sdks/python/v<version>` at the run's commit.

#### Scenario: Release
- **WHEN** the workflow runs from `main` with the package version, not yet published, and `dry-run` off
- **THEN** `nestlet@<version>` is on npm and `nestlet==<version>` is on PyPI, both with provenance, the three tags point at the commit and the Go module resolves from `sdks/go/v<version>`

#### Scenario: Dry run
- **WHEN** the workflow runs with `dry-run` on
- **THEN** every gate, `npm publish --dry-run` and the checks of the Python packages run, and nothing is published or tagged

#### Scenario: Dry run of a released version
- **WHEN** the workflow runs with `dry-run` on and a version that npm or PyPI already has or that is already tagged
- **THEN** it warns, runs every gate, `npm pack --dry-run` and the checks of the Python packages, and succeeds without publishing or tagging

#### Scenario: A registry refuses the package
- **WHEN** a registry refuses its package during a release
- **THEN** the run fails without creating any tag and names what was already published

### Requirement: A release run refuses a used version
The `sdk-release` workflow SHALL fail before building or publishing when the input version differs from `sdks/typescript/package.json` or from the version of the Python package, and, unless it is a dry run, when the version is already on npm, already on PyPI or already tagged.

#### Scenario: Version already published
- **WHEN** the workflow runs with `dry-run` off and a version that npm or PyPI already has or that is already tagged
- **THEN** it fails before building or publishing anything

#### Scenario: Packages at different versions
- **WHEN** the TypeScript and Python packages declare different versions
- **THEN** the workflow fails naming both, before building or publishing anything

### Requirement: One command prepares an SDK release
`bun run release:prepare sdk <version>` SHALL set the version of `sdks/typescript/package.json`, of the Python package and of their locks, and pin the engine and native libraries of the published host release in every SDK, refusing a version that is not `X.Y.Z` or not greater than the current one.

#### Scenario: Version not greater
- **WHEN** the owner runs `release:prepare sdk 0.4.0` with the package at 0.4.0
- **THEN** it exits nonzero and the packages are unchanged

#### Scenario: Host release without the runtime library
- **WHEN** the pinned host release does not publish the runtime library that Python loads
- **THEN** the command exits nonzero naming the missing file and the packages are unchanged

### Requirement: A release run waits for what it owns
After tagging, the `sdk-release` workflow SHALL wait until npm and PyPI serve the version and the Go module resolves from its tag, and fail when any does not. It SHALL then wait up to 10 minutes for the public Go proxy and, when the proxy does not serve the version, end successfully with a warning.

#### Scenario: Go proxy slow to serve
- **WHEN** the release was published and tagged but the public Go proxy does not serve the version within the wait
- **THEN** the run succeeds with a warning naming the version and the command to check it later

#### Scenario: Tag does not resolve
- **WHEN** the Go module does not resolve from its tag, or npm or PyPI does not serve the version, within the wait
- **THEN** the run fails

### Requirement: A release version covers the SDK API changes
Before an SDK version is written by `release:prepare sdk` or published by the `sdk-release` workflow, the exported Go, TypeScript and Python API SHALL be compared with the last SDK release. A removed or changed export SHALL require a minor or major bump over that release; additions alone or no change accept any greater version. An SDK absent from the last release SHALL have nothing to compare.

#### Scenario: Incompatible change with a patch bump
- **WHEN** an exported function was removed since 0.4.1 and the proposed version is 0.4.2
- **THEN** the check fails naming the removed export and the minimum version 0.5.0, and nothing is written or published

#### Scenario: Compatible change
- **WHEN** only exports were added since 0.4.1 and the proposed version is 0.4.2
- **THEN** the check passes

#### Scenario: First release of an SDK
- **WHEN** the last SDK release did not contain the Python SDK
- **THEN** its API requires no particular version and the other SDKs are still compared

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

### Requirement: Host releases publish the shared runtime library
A host release SHALL publish, beside its engine, the C-compatible runtime library for Linux x86-64, usable with glibc 2.28 or later, with its SHA-256 and signed provenance. An SDK release SHALL verify both before packaging the library.

#### Scenario: Library in a host release
- **WHEN** a host version is released
- **THEN** its release carries the runtime library, its checksum and provenance from the release workflow at that tag

#### Scenario: Library needs a newer glibc
- **WHEN** the built library requires a glibc newer than 2.28
- **THEN** the host release fails before publishing

### Requirement: Python packages are verified before publishing
Before publishing, the release SHALL install the built Python packages without network access and check that a Linux x86-64 installation carries the pinned engine and runtime library, that any other platform receives the package without an engine, and that each file leaves room under the registry's size limit.

#### Scenario: Offline installation
- **WHEN** the built packages are installed offline for Linux x86-64
- **THEN** every engine file matches the pinned manifest, the library matches its pin and reports the expected ABI version

#### Scenario: Other platform
- **WHEN** the built packages are resolved for macOS or for a Linux with musl
- **THEN** the package without an engine is selected

#### Scenario: Package too large
- **WHEN** a built Python package exceeds 90 MB
- **THEN** the release fails before publishing anything
