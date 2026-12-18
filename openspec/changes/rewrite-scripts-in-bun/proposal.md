## Why

`scripts/` holds nine Bash scripts (about 870 lines) whose names do not say what they do (`verify.sh real` runs the rig, `real-vm-tests.sh` runs Rust tests, `test-*.sh` test other scripts with shell tricks). The owner asked on 2026-12-18 to rewrite them as TypeScript run by Bun, using only Bun's runtime, organized by function, with clearer names.

## What Changes

- Every script under `scripts/`, including `scripts/macos-bundle/`, becomes TypeScript run by Bun, with no npm dependencies: only Bun's APIs (`Bun.$`, `Bun.spawn`, `Bun.file`, `Bun.write`, `bun test`) and Node built-ins Bun provides.
- A `scripts/package.json` (no dependencies) names the tasks: `bun run check`, `check:api`, `test:vm`, `test:rig`, `setup:ci`, `macos:build`, `macos:seal`, `macos:install-agent`, and `bun test` for the scripts' own tests.
- Layout by function: `scripts/check/`, `scripts/api/`, `scripts/vm/`, `scripts/rig/`, `scripts/ci/`, `scripts/macos/`, shared helpers in `scripts/lib/`, tests in `scripts/test/`.
- The shell tests (`test-verify.sh`, `test-real-vm-tests.sh`, `test-check-api-reasons.sh`) become `bun test` files with the same positive and negative cases.
- Bun (pinned version) becomes a prerequisite for contributors, CI (`oven-sh/setup-bun` pinned by commit) and the self-hosted real-VM runner. The macOS guest does not need Bun: `install-agent` is compiled with `bun build --compile` for darwin-arm64.
- **BREAKING (contributors and CI):** the old `scripts/*.sh` paths are removed in the same change; every caller (workflows, `sdks/go/Makefile`, docs, rig) moves to the new commands. No wrappers.

## Capabilities

- New: `repository-scripts`.
- Unchanged behavior: `verification-entry`, `repository-verification` (they describe the verification script generically; modes, checks, exit codes and human-review messages stay the same).

## Impact

`scripts/`, `.github/workflows/verify.yml`, `.github/workflows/real-vm.yml`, `sdks/go/Makefile`, `docs/development/{README,rig}.md`, `docs/runtime/conformance-evidence.md`, `README.md`, `docs/macos/README.md`.
