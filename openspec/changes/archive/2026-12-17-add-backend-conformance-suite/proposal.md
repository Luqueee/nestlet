# Proposal

## Why

The behavior every VM backend must provide (readiness, bounded stop, truthful cleanup, guest control, process execution, workspace disks, networking, OCI preparation) is specified, but verified only by `tests/real_qemu.rs`: 12 ignored tests in 2,800 lines that build QEMU configurations and require `/dev/kvm` directly. A second backend would have to copy that file or skip it, and nothing would make a skip visible or a missing capability a failure. After `introduce-vmm-backend` the backend boundary exists; this change makes parity checkable.

## What Changes

- Add a conformance suite: case definitions that take a backend under test and the capabilities it declares, run unchanged against every registered backend.
- Two tiers. **Lifecycle** cases need no guest agent (readiness, premature exit, invalid readiness, bounded stop, truthful cleanup, instance isolation, capability and platform rejection) and run in the default `cargo test --workspace` against a test backend, with no KVM. **Guest** cases (control, process execution, workspace disk, networking, OCI preparation, consumer API) need a real backend and fixtures and stay opt-in.
- Cases declare the capabilities they need. A case is skipped only for a capability the backend does not declare; skips are reported by name. A case for a declared capability that does not run, or fails, fails the suite.
- Move the backend-neutral cases out of `tests/real_qemu.rs` into the suite; keep QEMU-only checks (command line, `qemu-img` details) in a separate QEMU test file.
- Select the backend under test with `NESTLET_TEST_BACKEND` (default `qemu`; only `qemu` and the always-on test backend are registered).
- Document how to run each tier and how a new backend registers and what it must pass.
- No production code, wire format, fixture or CLI change.

## Capabilities

### New Capabilities

- `backend-conformance`: what shared evidence a VM backend must provide, how capability-gated cases are skipped and reported, and what default verification covers.

### Modified Capabilities

None.

## Impact

`crates/nestlet-runtime/tests` (new `conformance` modules and harness, trimmed `real_qemu.rs`, a new QEMU-specific test file, the `Host` setup in `tests/host_grpc/*`), `docs/runtime/README.md`. Default test runs gain lifecycle cases that need no hardware. Requires `introduce-vmm-backend`. The real-VM tiers are verified only on the documented Linux x86-64 QEMU/KVM host; the suite itself proves nothing about other backends until one is registered.
