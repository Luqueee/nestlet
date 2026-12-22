# sdk-layout Specification

## Purpose

A predictable place and shape for every SDK, so adding a language does not mean editing the repository's plumbing.

## Requirements

### Requirement: One folder per SDK
Each SDK SHALL live in `sdks/<language>/` and SHALL NOT place its files elsewhere in the repository except generated output the API description requires under its own folder.

#### Scenario: Adding a language
- **WHEN** an SDK for a new language is added
- **THEN** its files are under `sdks/<language>/` and no existing SDK's folder changes

### Requirement: Common commands
Each SDK SHALL provide documented commands to regenerate its generated output, check that committed output is current, run applicable shared conformance scenarios against a fake external host and an embedded runtime, and run all of its checks. Embedded real-VM tests SHALL state their platform and KVM prerequisites.

#### Scenario: Stale generated output
- **WHEN** the API description changes and an SDK's generated output is not regenerated
- **THEN** that SDK's check command fails and names the stale files

#### Scenario: Running both execution modes
- **WHEN** a contributor runs SDK conformance commands for embedded and external execution
- **THEN** the report distinguishes the modes and identifies skips and missing prerequisites

### Requirement: Documented contract
`sdks/README.md` SHALL explain how a new SDK consumes the shared versioned C ABI, generated models and error reasons, implements idiomatic language adapters, packages and tests native artifacts, and runs shared conformance. It SHALL retain the existing generated-output, handwritten-runtime size, external-host discovery and report-format requirements.

#### Scenario: Reading the contract
- **WHEN** a contributor reads `sdks/README.md`
- **THEN** it lists what a new SDK must provide and how to generate, package and verify its embedded and external execution paths
