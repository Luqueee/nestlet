# Proposal

## Why

A host release needed nine manual steps (bump seven crates and their pins, the lock, the manifest, build, pin and check the guest assets) before the tag that publishes it. The TypeScript SDK was published from a workstation with the owner's security key, and the Go SDK's tag was pushed by hand. The owner asked on 2026-12-19 for one command to prepare a release and for the SDKs to be published from CI with npm trusted publishing, tagging the Go SDK in the same run.

## What Changes

- `bun run release:prepare host <version>` bumps every crate in `crates/`, their `=` pins, `Cargo.lock` and `guest-assets.json`, then runs `guest:build`, `guest:pin` and `guest:check`. `bun run release:prepare sdk <version>` bumps `sdks/typescript/package.json` and its lock. Both refuse a malformed version or one that is not greater than the current one, before writing anything.
- New workflow `sdk-release.yml`, run by hand from `main` with a version: it checks the version against the package, npm and the existing tags, runs both SDK gates, publishes `nestlet` to npm through trusted publishing (OIDC; no stored token; npm attaches provenance), tags `sdks/typescript/v<version>` and `sdks/go/v<version>` and waits until npm and the Go proxy serve them. `dry-run` (the default) verifies and packs only.
- `sdks/typescript/package.json` names its repository (provenance needs it); its lock is brought to the package version.
- Docs describe both procedures and the one-time npm setting.

## Capabilities

### New Capabilities
- `sdk-releases`: SDKs are published from CI, with a shared version and provenance.

### Modified Capabilities
- `host-installation`: a host release is prepared by one command.

## Impact

`scripts/release/{prepare,version}.ts`, `scripts/test/release.test.ts`, `scripts/package.json`, `.github/workflows/sdk-release.yml`, `sdks/typescript/package{,-lock}.json`, `docs/development/README.md`, `sdks/typescript/README.md`. Publishing the SDK moves from the owner's security key to whoever can run workflows on `main`. npm must be told once to trust the workflow; until then the workflow can only run with `dry-run`.
