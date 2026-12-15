# Design

## Context

Fifteen files outside the package name `packages/client`. The package holds the SDK source, generated output (`src/facade`, git-ignored protobuf-es `src/generated`), tests (unit, real, conformance runner, support fakes), scripts and the Tinfra configuration that runs real-host tests.

## Goals / Non-Goals

**Goals:** one folder per SDK under `sdks/`; the same commands in each; moving without changing behavior.
**Non-Goals:** renaming the npm package; extracting a shared test library before a second SDK needs it; changing how the host is launched.

## Decisions

### `sdks/<language>/`
`sdks/typescript` replaces `packages/client`. The root keeps `api/` (source of truth), `crates/` (host, generator) and `sdks/`. `packages/` is removed when empty. Alternative: keep `packages/` and add `packages/go`. Rejected: the folder name implies npm workspaces and the design already chose `sdks/`.

### Common commands, per-language tooling
Each SDK exposes `generate`, `check:generated`, `conformance:fake` and `verify` through its own tool (npm scripts for TypeScript, `make` or `go` commands for Go), so CI and contributors learn one vocabulary. `sdks/README.md` states the contract each SDK meets (generated output committed and checked, runtime layer size reported, conformance runner and report format).

### Shared pieces stay where they are until a second SDK needs them
The conformance data and schema are already language-neutral under `api/conformance`. The host binary location and the lab environment variables are documented once in `sdks/README.md` instead of being extracted into code; extraction happens when Go needs them and the shape is known.

## Risks / Trade-offs

- [A path written by hand is missed] → grep for the old path and the CI, which runs every check, is the proof.
- [Git history of the moved files] → `git mv` keeps rename detection.

## Migration Plan

1. `git mv packages/client sdks/typescript`; update references; run every check.
2. Add `sdks/README.md` with the contract.
3. Remove `packages/` when empty.

Rollback: revert the commit.
