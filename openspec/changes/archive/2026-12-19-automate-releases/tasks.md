# Tasks

## 1. Preparation
- [x] 1.1 `scripts/release/version.ts`: version parsing, forward-only check, Cargo.toml and manifest edits
- [x] 1.2 `scripts/release/prepare.ts` (`release:prepare host|sdk <version>`)
- [x] 1.3 `scripts/test/release.test.ts`

## 2. SDK workflow
- [x] 2.1 `.github/workflows/sdk-release.yml`: guards, both gates, trusted publishing, Go and TypeScript tags, registry wait, dry run
- [x] 2.2 `repository` in `sdks/typescript/package.json`; lock at the package version

## 3. Docs
- [x] 3.1 Release procedures in `docs/development/README.md`, publishing in `sdks/typescript/README.md`

## 4. Verification
- [x] 4.1 `release:prepare sdk` and `host` on the tree, refusals, then reverted
- [x] 4.2 After merge: dry run of `sdk-release` from `main` (on the released 0.4.0 it rehearses with `npm pack`): run 50481128187, green
- [x] 4.3 After the owner configures the trusted publisher: first real SDK release: nestlet 0.4.1 with provenance, run 50483137849
