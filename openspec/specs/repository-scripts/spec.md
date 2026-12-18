# repository-scripts Specification

## Purpose

Keep the repository's own tooling in one runtime: TypeScript scripts run by a pinned Bun with no dependencies, named by what they do, organized by function and tested with `bun test`.

## Requirements

### Requirement: Repository scripts run on Bun
Repository scripts SHALL be TypeScript files executed by a pinned Bun version, using only Bun's runtime and the Node built-ins it provides, with no package dependencies.

#### Scenario: Fresh checkout
- **WHEN** a contributor with the pinned Bun runs a script task in a fresh checkout
- **THEN** it runs without installing any package

#### Scenario: Wrong or missing Bun
- **WHEN** Bun is missing or not the pinned version
- **THEN** the check fails naming the prerequisite

### Requirement: Named tasks organized by function
`scripts/package.json` SHALL expose each script as a task named for what it does, and each script SHALL live in a directory for its function, with shared code in `scripts/lib/` and tests in `scripts/test/`.

#### Scenario: Discover a task
- **WHEN** a contributor lists the tasks of `scripts/package.json`
- **THEN** local checks, API checks, real-VM tests, the rig, CI setup and the macOS bundle steps each appear under a descriptive name

### Requirement: Scripts have their own tests
The scripts' positive and negative cases SHALL run with `bun test` without KVM, network or a real host.

#### Scenario: A required check fails
- **WHEN** a test drives `check` with a failing tool
- **THEN** it observes a non-zero exit and the name of the failed step

### Requirement: The macOS guest needs no Bun
The step that runs inside a macOS guest SHALL be shipped as a compiled executable, so the guest needs no Bun installation.

#### Scenario: Install the agent in a guest
- **WHEN** the operator runs the installer as root in a macOS guest without Bun
- **THEN** it installs the agent and its LaunchDaemon
