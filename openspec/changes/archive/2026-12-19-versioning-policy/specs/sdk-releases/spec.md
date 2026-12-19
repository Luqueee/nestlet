## ADDED Requirements

### Requirement: A release version covers the SDK API changes
Before an SDK version is written by `release:prepare sdk` or published by the `sdk-release` workflow, the exported Go and TypeScript API SHALL be compared with the last SDK release. A removed or changed export SHALL require a minor or major bump over that release; additions alone or no change accept any greater version.

#### Scenario: Incompatible change with a patch bump
- **WHEN** an exported function was removed since 0.4.1 and the proposed version is 0.4.2
- **THEN** the check fails naming the removed export and the minimum version 0.5.0, and nothing is written or published

#### Scenario: Compatible change
- **WHEN** only exports were added since 0.4.1 and the proposed version is 0.4.2
- **THEN** the check passes
