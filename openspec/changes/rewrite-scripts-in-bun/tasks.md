## 1. Review

- [ ] 1.1 Owner reviews names, layout and the macOS guest approach.

## 2. Rewrite

- [ ] 2.1 `scripts/package.json` (tasks, pinned Bun, no dependencies) and `scripts/lib/` (step runner, tool version checks).
- [ ] 2.2 `check` (from `verify.sh local|integration`) and `test:rig` (from `verify.sh real`).
- [ ] 2.3 `check:api` with `api/reasons.ts`.
- [ ] 2.4 `test:vm` (from `real-vm-tests.sh`).
- [ ] 2.5 `setup:ci`.
- [ ] 2.6 `macos:build`, `macos:seal`, `macos:install-agent` (compiled guest executable).
- [ ] 2.7 Port the three shell tests to `bun test` with the same cases.

## 3. Callers

- [ ] 3.1 Workflows (`verify.yml`, `real-vm.yml`) install pinned Bun and call the new tasks.
- [ ] 3.2 `sdks/go/Makefile`, rig, docs and README use the new commands; delete every `scripts/*.sh`.

## 4. Verification

- [ ] 4.1 `bun test` in `scripts/`, `bun run check`, `bun run check:api`, a real rig run through `bun run test:rig`, and CI green on the pull request.
