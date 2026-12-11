# Proposal

## Why

Nestlet's local QEMU experiment demonstrates a possible execution path but is not a maintainable repository or a security boundary. Establish explicit, executable engineering contracts and a spec-driven workflow before moving runtime code into a new project.

## What Changes

- Establish a minimal Rust workspace, pinned toolchain and consistent Rust formatting, compilation, linting and dependency-policy checks.
- Define reviewed ownership and deny-by-default dependency boundaries for actual workspace members, checked against Cargo metadata with deterministic human-readable and machine-readable diagnostics.
- Evaluate existing architecture-analysis tools against representative Rust cases; implement only verified gaps, and document analysis limitations and failure behavior.
- Define narrowly scoped, reviewed architecture exceptions with reasons and detection of unused exceptions.
- Establish OpenSpec-led behavior changes, agent instructions, a CI verification policy, and tests for the policy checks themselves.
- Record a target repository layout and candidate component boundaries without creating speculative crates or approving public APIs, technology-specific packages, a license, or platform support.
- Keep the existing prototype separate; do not migrate runtime code, implement gRPC, create a Git repository, publish, or claim VM isolation in this change.

## Capabilities

### New Capabilities

- `architecture-governance`: registration, dependency policy, diagnostics, exceptions, and verification of architectural contracts.
- `repository-verification`: reproducible Rust workspace checks and truthful CI and OpenSpec verification practices.

### Modified Capabilities

None. Nestlet has no existing canonical OpenSpec capabilities.

## Impact

- Affects the future repository root, Rust workspace, architecture policy and tooling, contributor instructions, OpenSpec workflow, and CI.
- Architecture and developer-facing verification behavior will gain automated checks, not a public runtime API.
- External tooling and CI require pinned versions and documented prerequisites; adopting an architecture analyzer requires comparative evidence.
- Existing prototype at `/data/projects/nestlet-prototype.WmOpMB6v` remains an independent, Linux-only experiment and is not changed.
