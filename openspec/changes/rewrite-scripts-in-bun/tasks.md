## 1. Review

- [x] 1.1 Owner reviews names, layout and the macOS guest approach. (approved by the owner on 2026-12-18)

## 2. Rewrite

- [x] 2.1 `scripts/package.json` (tasks, pinned Bun, no dependencies) and `scripts/lib/` (step runner, tool version checks). (`lib/run.ts`, `lib/tools.ts`, `lib/hash.ts`)
- [x] 2.2 `check` (from `verify.sh local|integration`) and `test:rig` (from `verify.sh real`). (`jq` is no longer a prerequisite: the architecture result is parsed in-process)
- [x] 2.3 `check:api` with `api/reasons.ts`. (`perl` is no longer a prerequisite)
- [x] 2.4 `test:vm` (from `real-vm-tests.sh`).
- [x] 2.5 `setup:ci`.
- [x] 2.6 `macos:build`, `macos:seal`, `macos:install-agent` (compiled guest executable). (`macos:install-agent` writes `scripts/macos/dist/install-agent`, which `macos:build` copies into the guest with the plist; compiled once on Linux, not run)
- [x] 2.7 Port the three shell tests to `bun test` with the same cases. (`scripts/test/{check,vm,reasons}.test.ts`, 41 tests)

## 3. Callers

- [x] 3.1 Workflows (`verify.yml`, `real-vm.yml`) install pinned Bun and call the new tasks. (`cd scripts && bun run <task>`; the `full` job also runs `bun test`)
- [x] 3.2 `sdks/go/Makefile`, rig, docs and README use the new commands; delete every `scripts/*.sh`. (the Makefile and the rig call no root script; docs, READMEs and the SDK notes updated)

## 4. Verification

- [x] 4.1 `bun test` in `scripts/`, `bun run check`, `bun run check:api`, a real rig run through `bun run test:rig`, and CI green on the pull request. Verified by every PR since #141: `bun test`, `bun run check`, `bun run check:api` and `bun run test:rig` in CI and locally; guest-assets workflow also runs on Bun.
