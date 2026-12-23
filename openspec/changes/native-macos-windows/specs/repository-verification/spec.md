# Spec Delta

## ADDED Requirements

### Requirement: Native platforms are checked in pull requests
Every pull request that changes Rust code, a helper or the toolchain SHALL compile the workspace, run its lints and run the tests that need no guest on macOS aarch64 and Windows x86-64, with the toolchain pinned for Linux. A failure there SHALL block the change like one on Linux.

#### Scenario: Unix-only code
- **WHEN** a pull request adds code to a shared module that does not compile on Windows
- **THEN** the Windows job fails and names the file

#### Scenario: Test that cannot run on a platform
- **WHEN** a test needs a Linux feature
- **THEN** it is left out of the other builds by its platform condition, and does not report success without running

### Requirement: Evidence for real guests on macOS and Windows
A release SHALL NOT be described as supporting macOS or Windows until the scenarios of `macos-host` or `windows-host` were run on real guests with the programs of a release archive. The record SHALL give the commit, the system version, the hardware or runner, each scenario and its result, and the scenarios that were not run.

#### Scenario: Only compiled
- **WHEN** a platform compiles and passes its tests without guests, but nobody ran real guests on it
- **THEN** the documentation does not list it as supported

#### Scenario: A scenario was not run
- **WHEN** the record of a platform lacks a scenario of its host capability
- **THEN** the record names it as not run, and the documentation does not claim it
