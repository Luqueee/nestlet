# Tasks

## 1. Description and generator

- [x] 1.1 Move `crates/nestlet-runtime/proto` to `api/nestlet/v1` and add `api/nestlet/options.proto` with the annotation vocabulary; verify the host and the TypeScript SDK still build (`cargo check --workspace`, `npm run build` in the SDK).
- [x] 1.2 Annotate handles, methods, builder fields, defaults, units, validation, capability requirements and idempotence for the existing machine, image, volume, snapshot, file and network APIs; verify with a descriptor-level test that every request field is either annotated or explicitly marked internal.
- [x] 1.3 Add `crates/nestlet-codegen` (protoc plugin) emitting the TypeScript facade; verify with golden-file tests of the templates.
- [x] 1.4 Switch `sdks/typescript` generated surface to the generator output and replace hand-written model, builders and mapping; verify that all current unit tests pass without edits and `nestlet-codegen --check` passes in CI.

- [x] 1.5 Claim `nestlet` on npm, publish the TypeScript SDK under it and keep `@nestlet/client` as a re-exporting alias for one release; verify `npm view nestlet` and that an install of the old name resolves to the same exports. Published `nestlet@0.2.0` and `@nestlet/client@0.2.0` on 2026-12-18; `npm view` shows both (alias `latest` = 0.2.0, depends on `nestlet@0.2.0`), and a clean install of `@nestlet/client@0.2.0` exposes the same objects as `nestlet` for `.` (11 exports) and `./machines` (10).

## 2. Error reasons

- [x] 2.1 Define the reason enumeration and attach `ErrorInfo` in one host function; verify with host tests that every failure path of `error-reasons` carries a reason and no secret.
- [x] 2.2 Generate the SDK reason-to-kind tables and delete message matching; verify with the unit tests of every error kind and a test that rewording a message changes nothing.

## 3. Stream-bound leases

- [x] 3.1 Add the owner stream and reclaim on end or silence in the host; verify with host tests of owner exit, reconnect and cleanup order, and a real-host test of reclaim time.
- [x] 3.2 Remove renewal timers from the SDK; verify the lease unit and real tests pass.

## 4. Build plans

- [x] 4.1 Add the structured plan and host-side rendering and context rules; verify with host tests for rendering equivalence, ignore patterns and escaping paths.
- [x] 4.2 Reduce the SDK to plan submission and file streaming and delete Dockerfile rendering, tar and ignore code; verify with the existing build tests and the real build test.

## 5. Conformance

- [x] 5.1 Define the scenario format and port the scenarios already covered by unit and real tests; verify each names its OpenSpec scenario.
- [x] 5.2 Add the TypeScript runner and a CI job for fake and real hosts; verify the report lists passed, failed and skipped with host kind.

## 6. Second language

- [x] 6.1 Generate and hand-write the L2 runtime of the proof language; verify the conformance run passes and record its hand-written line count against the TypeScript baseline.
- [x] 6.2 Document how to add a language; verify by reading it against the proof SDK and listing any step it missed.
