## ADDED Requirements

### Requirement: One command prepares a host release
`bun run release:prepare host <version>` SHALL set every crate in `crates/` and every `=` pin between them to `<version>`, update `Cargo.lock`, set the version of `guest-assets.json`, and rebuild, repin and check the guest assets. It SHALL refuse, before changing any file, a version that is not `X.Y.Z` or not greater than the current one, and a crate that is not at the current version.

#### Scenario: Prepared release
- **WHEN** the owner runs `release:prepare host 0.2.4` with the crates at 0.2.3
- **THEN** every crate and pin is at 0.2.4, `guest-assets.json` names 0.2.4 with the digests of the rebuilt assets, and `guest:check` passes

#### Scenario: Version not greater
- **WHEN** the owner runs `release:prepare host 0.2.3` with the crates at 0.2.3
- **THEN** it exits nonzero naming both versions and no file changes
