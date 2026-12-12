# Tasks

## 1. Lock down current behavior

- [x] 1.1 Inventory the existing stub-script lifecycle tests (`tests/unit/lifecycle.rs`, `lifecycle_internals.rs`) and add characterization tests, using the same stub-executable technique, that record the QEMU argv for: default offline, network without forwards, network with forwards, workspace disk, OCI input disk, and a path containing a comma. Verify by running them on the unchanged code and committing them before any refactor.

## 2. `nestlet-vmm` crate

- [x] 2.1 Create `crates/nestlet-vmm` (`std` only), add it to the workspace members and register it in `architecture-policy.json` (classification `vmm`, owner, edge `nestlet-runtime -> nestlet-vmm`). Verify with `cargo run --locked -p workspace-inventory -- --json Cargo.toml architecture-policy.json` and the inventory unit tests.
- [x] 2.2 Define the machine description, platform, `MachineResources` (defaults 1 vCPU / 256 MiB, zero invalid), capabilities, backend, machine handle and disk-preparation interfaces. Unit-test default resources, zero rejection and capability lookups.
- [x] 2.3 Move `src/qemu/{launch,diagnostics,image}.rs` into `nestlet-vmm::qemu` behind `QemuBackend` (the readiness wait stays in the runtime and is adapted in 3.1); build the argv in a pure function; replace the tuple `ImageError` with a named struct carrying the same fields, including the optional child. Verify: the task 1.1 argv tests pass unchanged against the new builder and QEMU's declared capabilities are tested.

## 3. Runtime on the backend interface

- [x] 3.1 Rewire `Workspace` to hold the machine handle: validate platform, forwards and resources before `Resources::prepare`; use the handle for liveness, termination, diagnostics and the guest network failure marker; format `"{backend} stderr: …"` and launch errors as before. Verify: the existing lifecycle and lifecycle-internals unit tests pass with unchanged assertions.
- [x] 3.2 Make `Resources::prepare*` and workspace-disk publication use the backend's disk preparation; update `lib.rs` exports. Verify: existing resources unit tests pass; the base image is still never modified or removed.
- [x] 3.3 Take the guest resolver from the backend's declared network in `control.rs`. Verify with a control unit test whose test backend declares a resolver other than `10.0.2.3`.
- [x] 3.4 Add a test backend in the runtime tests that declares a non-x86-64 platform and a different resolver. Verify: unsupported platform and forwards-without-capability fail before any instance directory exists; a backend that cannot launch and one that exits before readiness each yield the labelled diagnostics, truthful cleanup and no handle.

## 4. Configuration surface

- [x] 4.1 Replace `HostAssets.qemu`/`qemu_img` with a backend selection; resolve unset tools on `PATH` with the current missing-tool error that names the tool and creates no resources. Update `Host::new` and the host unit tests.
- [x] 4.2 Add the required `backend` section to the host JSON; reject omission, an unknown kind and the former `assets.qemu`/`qemu_img` keys. Verify with the host gRPC config and launcher unit tests, including each rejection case.
- [x] 4.3 Update the TypeScript client (`model.ts`, `host/config.ts`, `host/startup.ts`, tests, README) to `host.backend`; apply the `/dev/kvm` check only for `qemu`. Verify with `npm --prefix packages/client run verify`.
- [x] 4.4 Update every ignored real-QEMU test and fixture config that builds `WorkspaceConfig`, `HostAssets` or host JSON so they compile and still express the same scenarios (`tests/real_qemu.rs`, `tests/host_grpc/*`, client smoke input).

## 5. Documentation and integration

- [x] 5.1 Update `README.md` and `docs/runtime/README.md`: the backend section, the new configuration shapes, a migration note listing the removed and renamed fields, and the exercised configuration (Linux x86-64, QEMU/KVM only).
- [x] 5.2 Run `bash scripts/test-verify.sh`, `bash scripts/verify.sh local` and strict OpenSpec validation, then the ignored real-QEMU tests that cover readiness and cleanup, workspace disk, networking, OCI preparation, the consumer API and host gRPC on the documented KVM host. Report any test not run.

## Workflow follow-up

- Human review of the interface (D2, D4, D8) before implementation starts; this proposal changes no code.
- Review before synchronizing or archiving the deltas. Update an installed host only when authorized and no workspace is active.
