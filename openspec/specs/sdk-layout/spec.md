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
Each SDK SHALL provide commands to regenerate its generated output, to check that the committed output is current, to run the conformance scenarios against the fake host, and to run all of its checks, documented in `sdks/README.md`.

#### Scenario: Stale generated output
- **WHEN** the API description changes and an SDK's generated output is not regenerated
- **THEN** that SDK's check command fails and names the stale files

### Requirement: Documented contract
`sdks/README.md` SHALL state what each SDK provides: committed generated output, a hand-written runtime whose size is reported, a conformance runner and report in the shared format, and how it finds the host binary for fake and real runs.

#### Scenario: Reading the contract
- **WHEN** a contributor reads `sdks/README.md`
- **THEN** it lists what a new SDK must provide and how to run each check
