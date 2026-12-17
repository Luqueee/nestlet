# Proposal

## Why

`nestlet-codegen` turns annotations in `api/nestlet/machines/v1/*.proto` into the public layer of both SDKs: builders, models, typed errors, validation, capability gates and size and deadline handling. The Rust host does not read those annotations, so most rules exist twice (annotation and Rust constant) and nothing but conformance tests keeps them equal. Two rules already differ (`timeout_ms = 0` in builds and an empty machine `name`). Standard Buf clients cover only messages and transport, so the generator cannot simply be deleted; it needs a planned retirement after the duplicated validation is gone.

## What Changes

- Make the host the only owner of validation. The SDKs keep language ergonomics (builders, typed errors, handles, size parsing, aliases, capability negotiation, retry and paging loops) but no longer repeat rules the host enforces.
- Remove the validation annotations from the protos once nothing consumes them, and the generator code that emits them.
- Write the ergonomic layer (operations, builders, network plans, public interface types) by hand in each SDK, and shrink `crates/nestlet-codegen` to a minimal generator that emits only what is a pure function of the protos: reply models with their wire converters and the reason table. The operation, builder, plan and streaming emitters, their annotations and their fixtures and goldens are removed.
- Move the two divergences to the host's behavior: build `timeout_ms = 0` means the default and an empty machine `name` means unnamed.

## Capabilities

### New Capabilities

- `sdk-host-validation`: the host is the single source of validation for machine requests; SDKs do not duplicate it.

### Modified Capabilities

None. It builds on `generate-sdk-from-api-spec` (still active) and must land after it or be coordinated with it.

## Impact

Both SDKs (generated and hand-written layers), `api/nestlet/**` annotations, `crates/nestlet-codegen`, its tests and CI checks, SDK documentation. Observable change: requests the SDK used to refuse locally with `ConfigError` fail with the host's structured error after the call. No known external callers; that is unconfirmed.
