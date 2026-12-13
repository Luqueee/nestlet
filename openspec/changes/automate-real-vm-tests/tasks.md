## 1. Real-VM entry point

- [x] 1.1 Inventory the real QEMU ignored cases, existing namespace wrappers and fixture builders; explicitly map all required commands and fixture inputs, including legacy-control and QEMU-specific cases.
- [x] 1.2 Implement one bounded entry point that validates prerequisites, runs the applicable cases without silent skips, preserves failures and cleans up resources on success and failure.
- [x] 1.3 Add focused deterministic checks for missing prerequisites, failures, skipped cases and cleanup without requiring KVM; do not treat these checks as real-VM coverage.

## 2. CI and documentation

- [x] 2.1 Add a manual-only workflow with a main-ref guard, least-privilege permissions, a dedicated isolated self-hosted KVM runner label, timeout and diagnostic retention; keep it off PRs.
- [x] 2.2 Document runner isolation, permissions, exact fixture provenance and preparation, invocation, cleanup and tested coverage, including the absence of a currently registered runner.

## 3. Verification

- [x] 3.1 Run focused entry-point checks, workflow validation and strict OpenSpec validation.
- [ ] 3.2 Run the actual workflow on a provisioned runner and report the tested revision, cases and outcomes; if unavailable, leave this task incomplete and report the missing runner instead of claiming real-VM verification.
