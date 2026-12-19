## MODIFIED Requirements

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

## ADDED Requirements

### Requirement: A release run waits for what it owns
After tagging, the `sdk-release` workflow SHALL wait until npm serves the version and the Go module resolves from its tag, and fail when either does not. It SHALL then wait up to 10 minutes for the public Go proxy and, when the proxy does not serve the version, end successfully with a warning.

#### Scenario: Go proxy slow to serve
- **WHEN** the release was published and tagged but the public Go proxy does not serve the version within the wait
- **THEN** the run succeeds with a warning naming the version and the command to check it later

#### Scenario: Tag does not resolve
- **WHEN** the Go module does not resolve from its tag, or npm does not serve the version, within the wait
- **THEN** the run fails
