# Proposal

## Why

`packages/client` is the only SDK and the repository assumes it: CI workflows, scripts, the generator, host fixtures and docs name that path. A second SDK (Go, the proof language of `generate-sdk-from-api-spec`) would either sit next to a TypeScript client under a folder named like an npm package, or force every reference to be edited at the moment a new language is added. The design of `generate-sdk-from-api-spec` already places SDKs under `sdks/`.

## What Changes

- Move the TypeScript SDK from `packages/client` to `sdks/typescript` and update every reference.
- Give each SDK the same shape: generated output, a small hand-written runtime, a conformance runner, and the same four commands (`generate`, `check:generated`, `conformance:fake`, `verify`), documented in `sdks/README.md`.
- Keep what is TypeScript-specific inside the SDK and what any SDK needs (host binary location, lab environment for real-host runs, conformance report format) documented once at the `sdks/` level.
- No change of package name, version or published artifacts: the name decision waits for publication.

## Capabilities

### New Capabilities
- `sdk-layout`: where SDKs live and what each one provides.

### Modified Capabilities
- None.

## Impact

- Paths in `.github/workflows/verify.yml`, `scripts/`, `crates/nestlet-codegen`, `crates/nestlet-runtime/tests/fixtures`, `api/conformance`, `docs/`, `README.md` and the OpenSpec change files that cite `packages/client`.
- `architecture-policy.json` entries for the package.
- No runtime or wire behavior changes.
