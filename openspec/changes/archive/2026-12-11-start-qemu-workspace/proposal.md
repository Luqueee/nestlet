# Proposal

## Why

Nestlet has repository governance but no runtime. A small, observable VM lifecycle is needed before adding image workspaces, process execution or a public SDK, without treating the independent prototype as production code.

## What Changes

- Implement a private lifecycle for one owned Linux guest: prepare isolated per-instance resources, launch QEMU, wait for a guest-originated readiness message, and terminate and reap the owned process before removing owned resources.
- Define bounded startup and shutdown, explicit errors and truthful cleanup reporting, including partial startup and concurrent instances. Instance directories are private and require exclusive use; detect replacement before cleanup, without claiming protection from concurrent external modification.
- Exercise the lifecycle using deterministic fixtures and a separately gated real-QEMU smoke test on an explicitly identified Linux x86-64/KVM host.
- Document prerequisites, ownership, readiness semantics, lifecycle limits and actual verification evidence.
- Keep the runtime in a non-publishable internal crate, with Rust visibility for workspace consumers but no stable public API or SDK; register a real Rust workspace member only as necessary to implement the lifecycle. A public API, package layout and cross-platform support require separate review.

## Capabilities

### New Capabilities

- `workspace-lifecycle`: Observable creation, readiness, termination and owned-resource cleanup for a VM-backed workspace.

### Modified Capabilities

None.

## Impact

- Rust workspace and its architecture registration, tests and documentation; exact crate and internal layout are design decisions for review, not approved by this proposal alone.
- QEMU and a controlled prebuilt guest fixture are local integration-test prerequisites, not newly claimed bundled or portable dependencies.
- Excludes OCI image import/building, Docker, forwarding, guest command execution, live logs, public SDK, crash recovery after host or controller death, and isolation or security guarantees. The independent prototype remains separate.
