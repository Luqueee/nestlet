# Design

## Context

Backend-neutral behavior is verified today in two places. `tests/unit/lifecycle*.rs` drive `Workspace::start` with stub shell scripts standing in for QEMU; they need no KVM but encode QEMU's command line. `tests/real_qemu.rs` (2,822 lines) holds 12 ignored tests that boot real guests: `workspace_exec`, `workspace_network_offline`, `workspace_default_dns`, `local_dns_http_https_and_proxy`, `default_dns_forwarder`, `forwarding_collision_and_isolation`, `guest_oci_preparation`, `workspace_disk`, `guest_control`, `guest_process_execution`, `guest_ready_and_owned_cleanup`, `consumer_api`, plus helpers. Its setup (`executable("qemu-system-x86_64")`, `/dev/kvm`, `control_fixture`) is QEMU-specific; most assertions are not. `tests/host_grpc/*` boot real guests through `Host`.

`introduce-vmm-backend` provides capabilities on the backend and a test backend in the runtime tests. This change depends on both. Per-test classification below comes from test names and the specs; it is confirmed while moving each test (task 3.1).

## Goals / Non-Goals

**Goals:**
- One definition of "correct backend behavior", parameterized by backend and capabilities.
- Lifecycle regressions caught by the default `cargo test --workspace`, without KVM.
- A skip can never hide a regression for a capability the backend claims.

**Non-Goals:**
- No second real backend, no hardware CI, no new fixtures and no production code change.
- No rewrite of test bodies. They move, and only their setup and backend-specific literals change.
- No replacement of the existing stub-script lifecycle unit tests; they stay as QEMU-specific tests.
- Guest cases do not run on the test backend (it has no agent).

## Decisions

**D1. A case is a function of a harness.** `Harness { backend, capabilities, fixture }` plus a declared `requires: &[Capability]`. A runner returns `Passed` or `Skipped { capability }`. A runner is needed because Rust treats an early `return` in a test as a pass.

**D2. Tiers and case mapping.** Each former `real_qemu_<case>` maps to the
same name without the prefix in `--test conformance`. The mapping covers all
12 real cases:

| Tier | Case | Requires |
|---|---|---|
| Lifecycle | `guest_ready_and_owned_cleanup` | none |
| Guest | `guest_control`, `guest_process_execution` | guest control |
| Guest | `workspace_exec`, `workspace_disk` | guest control, workspace disk |
| Network | `workspace_network_offline` | guest control, workspace disk, user-mode network, host forwards |
| Network | `workspace_default_dns` | guest control, workspace disk, user-mode network |
| Network | `default_dns_forwarder`, `local_dns_http_https_and_proxy` | guest control, user-mode network |
| Network | `forwarding_collision_and_isolation` | guest control, user-mode network, host forwards |
| Images | `guest_oci_preparation` | guest control, workspace disk, Linux OCI, user-mode network, host forwards |
| Images | `consumer_api` | guest control, workspace disk, Linux OCI |

The forwarder case reads the resolver from the backend's declared network.
The existing QEMU fixture still uses the QEMU subnet and guest gateway;
another backend supplies its own compatible fixture rather than inheriting
these conventions. The scripted tier additionally injects premature exit,
invalid or missing readiness, unconfirmed stop, and ownership faults:
these are runtime tests, not evidence that real guest failures were injected.

**D3. Backend selection.** `NESTLET_TEST_BACKEND` selects a registered backend (`qemu` by default); an unknown name fails instead of falling back. The test backend always runs the lifecycle tier. Registration is a function from name to a harness constructor, so a new backend adds one entry.

**D4. Skip accounting fails closed.** The suite aggregates outcomes into a table of case, tier, backend and result. It fails when a case fails, and when a case was skipped for a capability the backend declares or ran for a capability it does not. This is the only mechanism that turns a wrong capability flag into a visible failure.

**D5. The test backend's behaviors.** The test backend launches no VM: its launch connects to the control socket from a thread and acts out a scripted behavior (`Ready`, `ExitBeforeReady`, `InvalidReady`, `NeverReady`, `IgnoreTerminate`). It lets the lifecycle tier test stop and cleanup truthfulness without hardware, and it needs a negative test per behavior: the suite must fail when the backend lies, for example when stop reports success while the machine still runs.

**D6. Layout.** `tests/conformance.rs` registers the cases; `guest_conformance`
runs all 11 guest, network and image cases, and focused ignored wrappers allow
selection by name. `tests/conformance/registry.rs` selects the backend for
conformance and host gRPC. Vendor-specific diagnostics live in
`tests/conformance/qemu_specific.rs`; the QEMU stub-script tests stay in their
unit files. Real cases keep the documented fixture environment variables.

**D7. Move first, rewire second.** Moving test bodies as renames before touching setup keeps the diff reviewable and preserves the 2.8k lines of assertions. A mapping table from each old test to its case, tier and requirements goes in the change description.

## Risks / Trade-offs

- **Assertion drift while moving large tests.** Mitigation: D7, and every moved guest case must pass on the documented KVM host before merge; the count of old tests (12) and new cases is reconciled in the mapping table.
- **A wrong capability declaration hides a case.** Mitigation: D4 and capability review as part of backend registration; QEMU's declarations are checked against what its cases actually use.
- **Lifecycle tier on a scripted backend can mask real-VM-only failures.** Accepted: the guest tier and the real-QEMU lifecycle case remain the evidence for real behavior, and the docs say so.
- **The suite is shaped by one real backend.** A second backend may need new capabilities or cases; adding them is the extension point, not a redesign.

## Migration Plan

Test-only change; no rollout. Old test names (`cargo test … real_qemu_*` commands in `README.md` and `docs/runtime/README.md`) change and must be updated in the same change. Nothing to restart.
