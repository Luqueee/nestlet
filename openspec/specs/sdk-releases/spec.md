# sdk-releases Specification

## Purpose

Publish the TypeScript and Go SDKs together, at one version, only from CI: npm through trusted publishing with provenance, the Go module through its tag, never from a workstation and never reusing a version.

## Requirements

### Requirement: SDKs are published from CI
The TypeScript SDK SHALL be published to npm only by the `sdk-release` workflow, run by hand from `main`, through npm trusted publishing with provenance and no stored token, after both SDK gates pass. After npm accepts the package the workflow SHALL tag `sdks/typescript/v<version>` and `sdks/go/v<version>` at the run's commit and wait until npm and the Go proxy serve the version.

#### Scenario: Release
- **WHEN** the workflow runs from `main` with the package version, not yet published, and `dry-run` off
- **THEN** `nestlet@<version>` is on npm with provenance, both tags point at the commit and the Go proxy resolves `sdks/go@v<version>`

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
