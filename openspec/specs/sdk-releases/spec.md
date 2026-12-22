# sdk-releases Specification

## Purpose

Publish the TypeScript and Go SDKs together, at one version, only from CI: npm through trusted publishing with provenance, the Go module through its tag, never from a workstation and never reusing a version.

## Requirements

### Requirement: SDKs are published from CI
The TypeScript SDK SHALL be published to npm only by the `sdk-release` workflow, run by hand from `main`, through npm trusted publishing with provenance and no stored token, after both SDK gates pass. After npm accepts the package the workflow SHALL tag `sdks/typescript/v<version>` and `sdks/go/v<version>` at the run's commit.

#### Scenario: Release
- **WHEN** the workflow runs from `main` with the package version, not yet published, and `dry-run` off
- **THEN** `nestlet@<version>` is on npm with provenance, both tags point at the commit and the Go module resolves from `sdks/go/v<version>`

#### Scenario: Dry run
- **WHEN** the workflow runs with `dry-run` on
- **THEN** both gates and `npm publish --dry-run` run, and nothing is published or tagged

#### Scenario: Dry run of a released version
- **WHEN** the workflow runs with `dry-run` on and a version that npm already has or that is already tagged
- **THEN** it warns, runs both gates and `npm pack --dry-run`, and succeeds without publishing or tagging

### Requirement: A release run refuses a used version
The `sdk-release` workflow SHALL fail before building or publishing when the input version differs from `sdks/typescript/package.json`, and, unless it is a dry run, when the version is already on npm or already tagged.

#### Scenario: Version already published
- **WHEN** the workflow runs with `dry-run` off and a version that npm already has or that is already tagged
- **THEN** it fails before building or publishing anything

### Requirement: One command prepares an SDK release
`bun run release:prepare sdk <version>` SHALL set the version of `sdks/typescript/package.json` and its lock, refusing a version that is not `X.Y.Z` or not greater than the current one.

#### Scenario: Version not greater
- **WHEN** the owner runs `release:prepare sdk 0.4.0` with the package at 0.4.0
- **THEN** it exits nonzero and the package is unchanged

### Requirement: A release run waits for what it owns
After tagging, the `sdk-release` workflow SHALL wait until npm serves the version and the Go module resolves from its tag, and fail when either does not. It SHALL then wait up to 10 minutes for the public Go proxy and, when the proxy does not serve the version, end successfully with a warning.

#### Scenario: Go proxy slow to serve
- **WHEN** the release was published and tagged but the public Go proxy does not serve the version within the wait
- **THEN** the run succeeds with a warning naming the version and the command to check it later

#### Scenario: Tag does not resolve
- **WHEN** the Go module does not resolve from its tag, or npm does not serve the version, within the wait
- **THEN** the run fails

### Requirement: A release version covers the SDK API changes
Before an SDK version is written by `release:prepare sdk` or published by the `sdk-release` workflow, the exported Go and TypeScript API SHALL be compared with the last SDK release. A removed or changed export SHALL require a minor or major bump over that release; additions alone or no change accept any greater version.

#### Scenario: Incompatible change with a patch bump
- **WHEN** an exported function was removed since 0.4.1 and the proposed version is 0.4.2
- **THEN** the check fails naming the removed export and the minimum version 0.5.0, and nothing is written or published

#### Scenario: Compatible change
- **WHEN** only exports were added since 0.4.1 and the proposed version is 0.4.2
- **THEN** the check passes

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
