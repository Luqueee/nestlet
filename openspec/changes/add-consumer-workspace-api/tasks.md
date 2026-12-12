## 1. Host assets and preparation

- [x] 1.1 Add the module with `HostAssets`, `Host::new` and tool resolution from `PATH`; verify with unit tests that a missing tool or wrong-kind path fails naming the item and creates nothing.
- [x] 1.2 Add `Host::prepare` and `PreparedImage` (disk path, verified metadata) over `prepare_cached_guest_oci`; verify a unit test shows the lower layer's request is built with documented defaults and that errors are the existing `GuestOciError`.
- [x] 1.3 Add `PreparedImage::default_argv`; verify unit tests cover ENTRYPOINT+CMD, CMD only, ENTRYPOINT only and neither.

## 2. Start and run

- [ ] 2.1 Add `Host::start` and `Host::start_with` returning a control-ready `Workspace`; verify a unit test checks the built `WorkspaceConfig` and that `StartError` passes through unchanged.
- [ ] 2.2 Add `Workspace::run`, `RunOptions`, `Output` and `RunError` with the output cap and deadline; verify unit tests for under/at/over the limit, non-UTF-8 bytes, timeout with and without confirmed stop, and uncertain outcome.

## 3. End-to-end and documentation

- [ ] 3.1 Add one ignored real-QEMU test that prepares the OCI fixture, starts, runs a command and checks status and output, then prepares again and checks cache reuse; verify it passes with the pinned fixture.
- [ ] 3.2 Lead `docs/runtime/README.md` with the short path and state when to use the building blocks; verify the documented example is the one the real test runs.
- [ ] 3.3 Run `bash scripts/test-verify.sh && bash scripts/verify.sh local` and the four existing real-QEMU tests; verify they pass.

## Workflow follow-up

- Resolve the naming and shape decisions (Decisions 1, 2 and 5) with the maintainer before applying.
- Archive and sync the capability spec after review.
