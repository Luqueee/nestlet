# Tasks

## 1. Runtime boundary and controlled fixture

- [x] 1.1 After human review of the proposed workspace member and layout, create the smallest real non-publishable Rust member, use responsibility-based `snake_case` names, keep QEMU-specific code together without a driver abstraction, register its owner and allowed dependency edges, and expose only an unstable internal workspace API.
- [x] 1.2 Provide a controlled Linux guest fixture and minimal versioned readiness service with reproducible construction inputs, versions, checksum and documented prerequisites; do not download mutable assets implicitly during a test.
- [x] 1.3 Document the real-QEMU smoke prerequisites, opt-in invocation, host scope and explicit missing-prerequisite outcome.

## 2. Owned lifecycle

- [x] 2.1 Implement per-instance directory, writable overlay and control endpoint ownership; preserve the base image and clean partial preparations while retaining both original and cleanup errors. Check directory identity before each cleanup and retry; reject a missing or previously replaced directory.
- [x] 2.2 Launch the owned QEMU child and wait within a deadline for the guest readiness message while detecting launch failure, malformed input, disconnect and early child exit.
- [x] 2.3 Implement bounded explicit stop that terminates and reaps only the owned child, removes only owned resources, distinguishes failed cleanup, and handles repeated or concurrent stop safely.
- [x] 2.4 Under `tests/`, mirroring production responsibilities, add deterministic tests for concurrent instances, startup success and timeout, malformed readiness, early exit, preparation/launch failure, cleanup failure, repeated stop and directory replacement before cleanup, including partial preparation and retries; include tests needing private access as `#[cfg(test)]` modules without exposing a public API, and assert observable results and owned resources.

## 3. Real smoke and review

- [x] 3.1 Run the opt-in real-QEMU/KVM smoke using a controlled Linux guest; observe guest readiness, stop the owned child, and verify process exit and cleanup without signaling a parent or unrelated process.
- [x] 3.2 Run the repository's documented verification sequence and applicable focused tests; record exact commands, host, tool and fixture versions, actual results and unverified platforms or prerequisites.
- [x] 3.3 Review the implementation against the scenarios and record remaining limitations before requesting synchronization and archive; do not claim a public API, security boundary or cross-platform support.
