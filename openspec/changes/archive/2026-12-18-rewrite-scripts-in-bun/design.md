## Context

Today: `verify.sh` (local, integration, real), `check-api.sh` with `check-api-reasons.sh`, `real-vm-tests.sh`, `ci-tools.sh`, `macos-bundle/{build-bundle,seal,install-agent}.sh`, and three shell tests. Bun 1.4.2 is installed locally; CI uses `actions/setup-node` and has no Bun.

## Names

| Before | Task | File |
| --- | --- | --- |
| `verify.sh local` / `integration` | `check` / `check --integration` | `scripts/check/index.ts` |
| `check-api.sh` + `check-api-reasons.sh` | `check:api` | `scripts/api/check.ts`, `scripts/api/reasons.ts` |
| `real-vm-tests.sh` | `test:vm` | `scripts/vm/tests.ts` |
| `verify.sh real [RIG OPTIONS]` | `test:rig [RIG OPTIONS]` | `scripts/rig/run.ts` |
| `ci-tools.sh` | `setup:ci` | `scripts/ci/tools.ts` |
| `macos-bundle/build-bundle.sh` | `macos:build` | `scripts/macos/build.ts` |
| `macos-bundle/seal.sh` | `macos:seal` | `scripts/macos/seal.ts` |
| `macos-bundle/install-agent.sh` | `macos:install-agent` (compiles the guest executable) | `scripts/macos/install-agent.ts` |
| `test-*.sh` | `bun test` (in `scripts/`) | `scripts/test/**/*.test.ts` |

`macos-bundle/dev.nestlet.agent.plist` moves to `scripts/macos/`.

## Decisions

- **Runtime only.** No dependencies in `scripts/package.json`; types come from Bun's bundled declarations. Rationale: the owner asked for Bun's own API; nothing to audit or lock.
- **One step runner** in `scripts/lib/` prints `==> step`, runs a command, and on failure reports `Verification incomplete or failed at: <step> (exit N)`, as `verify.sh` does now; SIGINT/SIGTERM keep exits 130/143.
- **Same behavior.** Checks, their order, pinned tool versions, exit codes, the human-review and integration messages, and the rig pass-through (`test:rig` forwards its arguments unchanged and returns the rig's status) do not change.
- **Pinned Bun.** `scripts/package.json` declares `packageManager`/`engines` with the exact Bun version; `check` refuses another version like it refuses another Rust.
- **macOS guest.** `install-agent` is TypeScript compiled into a darwin-arm64 executable (`bun build --compile --target=bun-darwin-arm64`) that `macos:build` copies into the guest with the plist; it still must run as root there.
- **Test seams.** The environment seams used by `test-real-vm-tests.sh` stay environment variables, so tests drive the scripts as subprocesses with fake tools on `PATH`.

## Risks

- Bun becomes a required tool in CI and on the self-hosted runner; a missing Bun fails with a named prerequisite.
- A compiled darwin executable cannot be exercised on Linux; it is verified on the Mac only, as today.
- Behavior drift in a rewrite: each old shell test case is ported, and the CI jobs run the new commands before the old files are deleted.
