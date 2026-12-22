# Proposal

## Why

The host and the SDKs have shipped on two version lines with SemVer 0.x rules that were followed but never written, nothing checked that an SDK version was big enough for its API changes, and the release files had checksums but no proof of where they were built. The owner agreed on 2026-12-19 to write the policy, check SDK versions against their API and attest the release files.

## What Changes

- A "Versioning" section in `docs/development/README.md`: the two lines, the 0.x bump rules for host and SDK, the `v1` API rule (`buf breaking`, `v2` for an incompatible API), what 1.0 means, and a host/SDK compatibility table checked against published binaries.
- `bun run release:check-sdk <version>` compares the exported Go and TypeScript API with the last SDK release and refuses a version that does not bump the minor for an incompatible change; `release:prepare sdk` and the `sdk-release` workflow run it before writing or publishing.
- The `release` job of `guest-assets.yml` records SLSA build provenance (`actions/attest-build-provenance`, Sigstore) for the guest assets, the tarball and `install.sh`; the README says how to verify it.

## Capabilities

### Modified Capabilities
- `sdk-releases`: the version of an SDK release covers its API changes.
- `host-installation`: release files carry build provenance.

## Impact

`scripts/release/`, `scripts/test/`, `scripts/package.json`, `scripts/ci/tools.ts`, `.github/workflows/{sdk-release,guest-assets}.yml`, `docs/development/README.md`, `README.md`. Releases up to v0.2.3 stay without attestations.
