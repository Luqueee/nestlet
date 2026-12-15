# Proposal

## Why

The TypeScript SDK repeats, by hand, behavior that does not depend on TypeScript: public types, builders, validation, request mapping, error kinds (matched today by regular expressions over host messages), lease renewal, reference staleness, observation freshness and the rendering of Dockerfiles and build contexts. About 4,000 hand-written lines of `packages/client/src` would have to be rewritten and kept equivalent for every additional language. The goal is one core, the host, and the smallest possible layer on any language.

## What Changes

- Describe the host API once, in the `.proto` files plus annotations (handles, methods, builder fields, defaults, units, validation, capability requirements, error reasons, retry rules), so that nothing the SDKs need lives only in prose or in code.
- Generate from that description the types, builders, handle classes with their methods, validators, error enumeration, capability gating, retry wrappers, documentation tables and the conformance harness, for TypeScript first and later for at least one other language.
- Carry error kinds on the wire as a reason code, not as text to match.
- Move behavior from the SDK to the host: tie a machine's lease to an open stream, return reference staleness as wire data, and accept a structured build plan that the host renders and runs.
- Define conformance scenarios as language-neutral data that every SDK runs against the same host.
- **BREAKING** (pre-1.0): host wire changes for errors, leases and builds; the TypeScript package keeps its public API and passes its current tests unchanged.

## Capabilities

### New Capabilities
- `api-description`: the single machine-readable description of the host API and what it must express.
- `sdk-generation`: what is generated, what each language writes by hand, and how drift is prevented.
- `sdk-conformance`: language-neutral scenarios that every SDK must pass.
- `error-reasons`: errors identified by stable reason codes, with their details, on the wire.
- `stream-bound-leases`: a machine's lifetime tied to an open stream instead of client timers.
- `build-plans`: image builds submitted as structured plans and rendered by the host.

### Modified Capabilities

None in `openspec/specs/`. The unarchived change `design-typescript-machine-sdk` defines `typescript-workspace-client`, `host-workspace-api` and the other SDK capabilities this change reshapes; its requirements stay valid and are satisfied differently.

## Impact

- `crates/nestlet-runtime/proto/*.proto` gain annotations and the new messages; the host gains lease streaming, structured errors and the build-plan renderer.
- New generator crate and new top-level `api/`, `sdks/` and `conformance/` directories; `packages/client` becomes `sdks/typescript` (see design).
- CI gains generation drift checks and the conformance run per SDK.
- Existing OpenSpec change `design-typescript-machine-sdk` is unaffected until archived; tasks 4.2 onward are not blocked by this change.
