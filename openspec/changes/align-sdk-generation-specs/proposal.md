## Why

Archiving `generate-sdk-from-api-spec` made its requirements canonical, but `retire-nestlet-codegen` (archived 2026-12-17) already moved operations, builders, plans and handles to hand-written code and removed the method annotations. Two canonical requirements now describe a generator and an annotation vocabulary that no longer exist.

## What Changes

- `sdk-generation`: "Generated surface" is replaced by "Generated models and reason tables", naming what `nestlet-codegen` still emits (models with their wire converters, Go type aliases, error reason tables). "Minimal hand-written layer" adds operations, builders, plans and capability checks to the hand-written layer, still barring behavior the host owns.
- `api-description`: "Annotations describe behavior, not syntax" is replaced by "Annotations describe models and errors", covering the remaining vocabulary (models, field naming and representation, model validation, resource handles, error kinds) instead of methods, builder fields, capability requirements and retry.

No code, wire or SDK change; this records the shape already on `main`.

## Impact

Specs only: `openspec/specs/sdk-generation/spec.md`, `openspec/specs/api-description/spec.md`.
