# Tasks

## 1. Hardware spike (gates everything after the platform model)

- [x] 1.1 On the Mac, build a throwaway Swift probe (outside the workspace, not committed) that installs a macOS guest from a restore image supplied by the user into a raw disk, auxiliary storage and hardware model; verify by booting it past first-boot setup and recording host and guest macOS builds (design, S1-S2)
- [x] 1.2 With the probe, boot the installed guest with no window and the probe running as a background process; verify and record whether a graphics device is required and whether a host login session is required
- [x] 1.3 Add a vsock device and host listener; from the guest (after first-boot setup with Remote Login on) run a Darwin program that connects to the host port; verify bytes round-trip in both directions
- [x] 1.4 Place a LaunchDaemon that runs that program at boot; power-cycle and verify it connects with nobody logged in
- [x] 1.5 Clone disk and auxiliary storage with `clonefile`, boot two instances with different machine identifiers, then try a third; verify and record the framework's refusal text
- [x] 1.6 Record results, versions and any deviation in `design.md` (D0); if (c) or (d) failed, stop and revise this change with the user

## 2. Platform model and wire

- [ ] 2.1 Add `Os::MacOs`, `Platform::MACOS_AARCH64`, the `Boot` enum and optional `Capabilities::console` in `nestlet-vmm`; migrate QEMU and VZ-Linux and verify `cargo test -p nestlet-vmm` including the unchanged QEMU argv tests
- [ ] 2.2 Add `OS_MACOS` to the protocol `Os` enum and map it in the runtime's negotiation; verify negotiation tests for macOS accepted, mismatched platform rejected and unknown OS rejected
- [ ] 2.3 Reject unsupported boot kinds before any resource exists in both backends and the test backend; verify unit tests for QEMU+macOS boot and VZ-macOS+Linux boot leave no instance directory

## 3. Bundle and instance preparation

- [ ] 3.1 Implement bundle manifest parsing and whole-bundle verification (missing, extra, mismatched file, bad version); verify unit tests for each failure naming the file and no write to the bundle
- [ ] 3.2 Implement per-instance clones of disk and auxiliary storage with `clonefile`, failing without fallback, and a fresh machine identifier file; verify tests that two instances diverge independently and that unsupported cloning leaves no disk (runs on the Mac)
- [ ] 3.3 Add `guest` and `bundle` to the VZ host configuration with the rejections in `vz-backend`; verify config tests for every rejected combination

## 4. Helper

- [ ] 4.1 Add the macOS boot mode to `nestlet-vz-helper` (platform, auxiliary storage, machine identifier, entropy, vsock listener bridging to `--control-socket`) and the argv construction from `Boot::MacOs`; verify argv unit tests and that Linux flags are rejected in macOS mode and vice versa
- [ ] 4.2 Add the `install` subcommand (restore image in; disk, auxiliary storage, hardware model out); verify on the Mac that the resulting bundle boots to Setup Assistant

## 5. Darwin agent

- [ ] 5.1 Add `platform/macos` to `nestlet-agent` (vsock client with retry, `posix_spawn` process execution with output and exit status, process-group termination, shutdown) and negotiate platform macOS aarch64 advertising only guest-root execution; verify unit tests for the transport framing against a socketpair, and `cargo check --target aarch64-apple-darwin` for the agent on the Mac
- [ ] 5.2 Add the LaunchDaemon plist and install script; verify on the Mac that the agent starts at boot and restarts after being killed

## 6. Bundle tooling and docs

- [ ] 6.1 Add `scripts/macos-bundle/` (install, agent install over SSH, seal with manifest) and `docs/macos/README.md`; verify by building a bundle from scratch following only the documentation, using the framework's first-boot provisioning on a macOS 27 host, and recording each manual step
- [ ] 6.2 Document the evidence table (hosts, guest builds, scenarios run, everything else untested) and remove the stale QEMU-based `docs/macos/portability-test.md`; verify no document claims networking, save/restore, a minimum version, performance, security or licensing

## 7. Runtime and conformance

- [ ] 7.1 Add the non-OCI lifecycle path for guests without workspace support (no preparation guest, no workspace/input disk) and reject image, disk, network and forward requests up front; verify unit tests that each leaves no instance directory
- [ ] 7.2 Register the macOS guest in the conformance suite (`NESTLET_TEST_BACKEND=vz`, bundle named in the environment) with named skips for undeclared capabilities; verify the default workspace tests pass on Linux and the skips are listed
- [ ] 7.3 On the Mac run lifecycle and guest-root cases against a freshly built bundle, including `uname -sm` = `Darwin arm64`, boot with nobody logged in, two concurrent instances, the third refused with the framework's reason and nothing left behind; record host/guest versions, bundle digest and timings in the docs

## 8. Integration checks

- [ ] 8.1 Run `cargo fmt --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked`, `scripts/test-verify.sh`, `scripts/verify.sh local` and `openspec validate --all --strict --no-interactive`; verify all pass or the failure is reported with its cause
- [ ] 8.2 Re-run the full real QEMU/KVM verification (`scripts/real-vm-tests.sh`) and verify the QEMU path is unaffected by the boot-enum change

## Workflow follow-up

- Human review of this change and its scenarios before implementation (see `AGENTS.md`); no approval is implied by any local check.
- Archive the change after the project's review requirements are satisfied.
