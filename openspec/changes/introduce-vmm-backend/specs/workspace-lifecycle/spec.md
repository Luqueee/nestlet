# Spec Delta

## MODIFIED Requirements

### Requirement: Failure and scope are observable
The runtime SHALL distinguish preparation, launch, readiness, premature process exit and cleanup failures with actionable context. Its documentation SHALL state the exercised host configuration, guest fixture and known limitations; passing tests SHALL NOT claim untested platform compatibility, crash recovery or a security boundary.

#### Scenario: QEMU is unavailable
- **WHEN** the required QEMU executable cannot be started
- **THEN** start reports the launch failure and the outcome of cleanup

#### Scenario: Another backend is unavailable
- **WHEN** the executable the selected non-QEMU backend requires cannot be started
- **THEN** start reports the launch failure, names the backend, and reports the outcome of cleanup

#### Scenario: Unverified platform
- **WHEN** the lifecycle has only been exercised on one host configuration
- **THEN** the documented evidence identifies that configuration and does not imply other platforms have passed
