# Tasks

## 1. Evaluate architecture tooling

- [x] 1.1 Build isolated representative fixture workspaces covering allowed and forbidden edges, unknown and stale registrations, renamed dependencies, normal/dev/build kinds, optional features and target conditions.
- [x] 1.2 Evaluate arch-lint and at least one suitable existing alternative against the same fixtures, failure behavior, exception coverage and machine-readable diagnostics; record exact versions, commands, results and limitations.
- [x] 1.3 Verify fixture outcomes and analyzer failure paths, including malformed policy, unavailable metadata and analysis errors.

## 2. Baseline and authority

- [x] 2.1 Establish the smallest useful Rust workspace and its first real policy-checking responsibility; pin the Rust toolchain, lockfile, required components and tooling versions without adding placeholder crates.
- [x] 2.2 Document the actual workspace members, ownership, local prerequisites, supported analysis configurations, agent instructions and OpenSpec workflow; distinguish this planning change from implemented runtime behavior.
- [x] 2.3 Define Rust formatting, compilation, lint, test and dependency-policy checks, including explicit treatment of unavailable tools, advisory data and unresolved project licensing.
- [x] 2.4 Verify the baseline with its documented commands and record actual results, prerequisites and configuration scope.

## 3. Enforce and test architecture contracts

- [x] 3.1 Select the simplest maintained solution satisfying the specified contracts; implement only demonstrated gaps and document unexamined Rust semantics and supported feature/target combinations.
- [x] 3.2 Define and validate the policy schema for actual Cargo workspace members, owner and classification, allowed directed edges and exact-scope exceptions; reject stale, conflicting and malformed entries.
- [x] 3.3 Implement deny-by-default checks against Cargo metadata and any manifest declarations required for the documented configuration scope; report unsupported or failed analysis honestly.
- [x] 3.4 Provide stable deterministic rule identifiers, actionable human diagnostics, versioned machine-readable output, and distinct non-success results for violations and analysis errors.
- [x] 3.5 Implement exception validation and visibility of pending human review; reject expired, unused and overly broad exceptions. Specify integration evidence requirements without treating local records or simulated approvals as actual human review.
- [x] 3.6 Run isolated positive, negative and error-path tests for inventory, dependency kinds and configurations, diagnostics, exceptions and incomplete analysis.

## 4. Verification workflow

- [x] 4.1 Document and implement the reproducible local verification sequence, including OpenSpec validation and the checks' actual supported scope; test missing prerequisites and failing checks.
- [x] 4.2 Define CI checks consistent with local verification, including explicit non-success for failed, skipped or interrupted required checks and unverified platforms; configure review enforcement only when an authorized review platform exists.
- [x] 4.3 Run all applicable documented baseline, architecture, fixture and OpenSpec checks; record exact commands, results and unverified cases. Do not claim real VM, platform, isolation or runtime verification for this change.
