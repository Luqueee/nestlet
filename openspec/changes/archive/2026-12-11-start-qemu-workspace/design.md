# Design

## Context

The new repository contains only the architecture checker. The separate Linux x86-64/KVM spike (`/data/projects/nestlet-prototype.WmOpMB6v`) starts QEMU with a private Unix socket, receives a guest agent's `ready`, and only then imports an OCI image. Its shutdown uses forced process termination and ignores cleanup errors; abrupt controller death can leave files. This is prototype evidence, not a component to copy or a security guarantee. See `proposal.md` for scope.

## Goals / Non-Goals

**Goals:** Define a testable, internal lifecycle with explicit ownership, guest readiness and truthful results before adding higher-level features.

**Non-Goals:** A stable Rust or TypeScript API, an extensible driver interface before a second implementation exists, arbitrary guest operations, OCI/Docker, networking, adoption of surviving VMs, or a supported platform matrix.

## Decisions

### Boundary and files

Propose one real non-publishable workspace member `crates/nestlet-runtime`, registered under the architecture policy, containing lifecycle orchestration and the QEMU-specific implementation. It may expose Rust items to workspace consumers; these are internal and carry no stability promise. Follow Rust's `snake_case` for files and modules; name files for their responsibility without repeating the parent directory. Illustrative target, not permission to create additional crates or stable public interfaces:

```text
crates/nestlet-runtime/
├── Cargo.toml
├── src/
│   ├── lib.rs              # internal workspace entry
│   ├── lifecycle.rs        # instance ownership and states
│   ├── error.rs            # lifecycle and cleanup errors
│   └── qemu/
│       ├── mod.rs
│       ├── launch.rs       # QEMU arguments and child ownership
│       └── readiness.rs    # private guest-ready channel
└── tests/
    ├── unit/
    │   ├── lifecycle.rs    # private lifecycle test module
    │   └── qemu/           # private QEMU test modules
    └── fixtures/           # guest and controlled-child fixture inputs
```

The workspace member is not a released package or stable public API. Rust visibility serves internal workspace consumers; publishing and a stable API require a separate decision. Group QEMU-specific code together and keep shared lifecycle and cleanup logic outside it. Do not introduce a driver interface, registry or abstraction for a hypothetical second implementation. If another implementation becomes a real requirement, design a common capability boundary and organize equivalent adapters consistently then. Register ownership and allowed edges for actual members, and avoid using the checker crate as a runtime dependency.

### Lifecycle and readiness

A caller supplies explicit local paths to QEMU and a controlled, read-only guest base/fixture; no automatic download, mutable image tag, host Docker socket or network access is required at runtime. Create a unique private instance directory, then register every owned resource immediately as it is created. Create a separate writable overlay and control endpoint per instance. Launch with argument vectors, not a shell. The guest fixture must contain a minimal readiness service that sends a single versioned ready message over the private channel after it starts. Its reproducible construction inputs, versions, checksum and host prerequisites must be documented; no copied opaque binary or unauthenticated download counts as a reproducible fixture. No implementation of general guest exec is implied.

Connection alone is not readiness. Start waits for the valid guest message while also observing child exit, channel errors and one finite deadline. Failure retains its cause and triggers bounded cleanup. A returned internal handle owns the child and resources; no process is identified or killed solely by an old PID or a process-name match. Concurrent operations must serialize their state transitions; a second stop after successful cleanup is a no-op, while an earlier incomplete cleanup remains an error rather than being represented as success.

### Shutdown and cleanup

The first implementation may forcibly terminate the owned QEMU child; it does not promise a graceful guest shutdown. Wait for the actual child to exit and be reaped before removing resources. Instance directories are private and require exclusive use: external processes must not rename, replace or mutate them during the lifecycle. Before each cleanup attempt, including cleanup of failed preparation and retries, verify that the directory is the instance's original directory; if it is missing or replaced, report incomplete cleanup without removing the replacement. The identity check and removal are not atomic, so this does not protect against a process modifying the path concurrently after the check. On a bounded termination or cleanup failure, retain enough context to report the stage and owned paths. A cleanup attempt must preserve both startup's original error and cleanup failure. Drop can provide best-effort fallback, but explicit stop is the only success-reporting cleanup boundary; abrupt controller/host death and later reconciliation are out of scope.

### Verification

Fast, deterministic tests exercise the real lifecycle orchestration with controllable child/readiness fixtures: success, connected without readiness, malformed message, early exit, startup deadline, partial preparation, cleanup failure, repeated stop and concurrent ownership. Put test files and fixtures under `tests/`, mirroring production responsibilities; include tests requiring private access as `#[cfg(test)]` modules via explicit paths from production module declarations, without exposing a public API merely for tests. Fakes must not prove real QEMU integration. A separate opt-in smoke uses a real QEMU/KVM process and controlled guest fixture on the stated Linux host, observes guest readiness, then verifies child termination and owned resource removal. Use only child handles created by the test; no process-group or parent signals. Report missing KVM, fixture or QEMU as unverified, never as a passing integration test. Do not claim other operating systems, CPU architectures or host environments.

## Risks / Trade-offs

- A guest readiness message proves only its service reached that point; it says nothing about workload or network readiness.
- Forced termination may lose guest data; writable per-instance disks are explicitly disposable in this phase.
- Controller or host crashes can leave files or processes. Safe cross-process recovery needs its own design and identity rules.
- A same-user process can replace the instance path after the identity check and before removal. Exclusive use is required; this design is not protection against concurrent external modification.
- QEMU is cross-platform, but this design's first test uses Linux-specific facilities; portability remains unverified.
- A fixture with unaudited or mutable inputs undermines repeatability; keep construction and integrity evidence explicit and do not silently fetch guest assets.
