# Tasks

Tasks 1-6 are verifiable on the Linux x86-64 development host. Task 7 needs an Apple Silicon Mac and must not be ticked off, or reported as done, without a documented run on one.

## 1. Backend declares platform and console

- [x] 1.1 Inventory how the architecture policy treats non-Cargo components; create `helpers/vz/` (Swift package, not a Cargo member) and add a policy entry only if the policy demands one. Verify with `cargo run --locked -p workspace-inventory -- --json Cargo.toml architecture-policy.json`.
- [x] 1.2 Add `console` to `Capabilities` (QEMU `ttyS0`); build `console=<name>` in `lifecycle` from the backend; make `Host::workspace_config` take the platform from the backend and reject a backend with several platforms. Verify: existing lifecycle unit tests and the QEMU argv characterization tests pass unchanged; add a test backend with another console and platform and assert both reach the command line and the workspace config.

## 2. Raw disks and format-derived names

- [x] 2.1 Derive disk file names (`overlay`, `workspace`, `disk`) from the backend's `overlay_format` in `resources.rs`, `guest_oci.rs`, `guest_oci/cache.rs`; put platform and disk format in the OCI cache key and bump its version. Verify: unit tests show different keys for different platform or format, QEMU names stay `*.qcow2`, existing cache tests updated for the new key.
- [x] 2.2 Parameterize `nestlet-images` selection and its error text by guest architecture (`amd64`/`arm64`), with the platform passed from the host. Verify with tests for an arm64 layout selected for aarch64, rejected for x86-64 (and the reverse), omitted-platform configuration matching, and the wrong-architecture failure message.

## 3. VZ backend in `nestlet-vmm`

- [x] 3.1 Add `vz` module behind `VzBackend { helper, clone_tool }`: capabilities (Linux aarch64, console, no user network), a pure function from `MachineSpec` and control socket to helper argv, launch as a child with stderr captured as `vz` diagnostics, and `Machine` over that child. Verify with argv unit tests (disk order and `ro`, resources, cmdline with unusual characters, no network flags) and a stub-helper launch test (exit before ready, exit 0, termination, stderr diagnostics).
- [x] 3.2 Implement `DiskStore` for raw clones through the clone tool (`cp -c`): `create_overlay`, `convert_overlay`, no full-copy fallback, no base modification, own-file cleanup on failure. Verify with argv tests and stub-tool tests for success, tool failure and a missing base.
- [x] 3.3 Add `BackendConfig::Vz { helper }`, `Host::new` resolution (absolute, exists, executable; macOS aarch64 only) and the `vz` variant in host JSON (`deny_unknown_fields`, `kind` tag). Verify with config unit tests for valid, wrong host, relative, missing, non-executable and unknown-field cases; host selection tests run on Linux by injecting the host triple.

## 4. macOS host portability

- [x] 4.1 Replace `/proc/self/fd` enumeration in `nestlet-images/src/input.rs` and the `/proc/sys/kernel/random/uuid` read in `cli.rs` with portable equivalents; keep Linux behavior and tests.
- [x] 4.2 Make no-clobber publication and fs-verity target-aware in `materialize.rs` and `guest_oci/cache`: Linux unchanged; macOS uses an exclusive rename and treats fs-verity as unavailable (whole-disk hash on reuse). Verify with the existing concurrent-publication and damaged-entry tests, plus a test that forces the no-verity path on Linux.
- [x] 4.3 Check the workspace compiles for `aarch64-apple-darwin` (`cargo check --target`, installing the target if the toolchain allows). If the target cannot be installed or a crate needs the macOS SDK, record that exact limit; do not claim a macOS build. Result: `cargo zigbuild --workspace --exclude nestlet-agent --target aarch64-apple-darwin` (library and binaries, zig 0.17.1 from PyPI `ziglang`, no macOS SDK) compiles and links. Not covered: `nestlet-agent` (guest-only; Linux `libc` interfaces) and `--all-targets` (the materialization and real-CLI tests use Linux-only APIs); nothing was run on macOS.

## 5. Helper and guest fixtures

- [x] 5.1 Write the Swift helper per design D2/D3: flags only, direct Linux boot, ordered virtio block disks, named `nestlet.control` console port over a connection to the control socket, a console port attached to stderr, exit codes and one-line reasons, no extra devices. Add a build script and an entitlements file; document the ad-hoc signing command. On Linux, verify only that the script reports a missing toolchain clearly; compilation is task 7. Result: flag parsing (`Sources/HelperOptions`) has XCTest cases, including the exact argument list the Rust backend builds, that pass in a Swift 5.10 Linux container; the Virtualization.framework code in `main.swift` is only syntax-checked (`swiftc -parse`) and was never compiled or run; `build.sh` exits with the reason on a non-macOS host.
- [x] 5.2 Add a reproducible aarch64 guest fixture build next to the x86-64 one (kernel with virtio block and console built in, agent and OCI helper for aarch64, initramfs, raw base and blank images) with pinned hashes. Verify what can be built on the Linux host (cross-compiled agent and helper, initramfs layout); record what needs a native or emulated aarch64 build. Result: everything (kernel `Image`, init, process, agent and OCI helper, initramfs, raw disks) is cross-built on the Linux x86-64 host in a pinned builder image; two builds are bit-identical; `check-boot.sh` boots it to the readiness message on QEMU TCG (`virt`, Cortex-A72). Needs a Mac and is not done: booting under Virtualization.framework (7.1).

## 6. Client, conformance, documentation

- [ ] 6.1 Add `vz` to the TypeScript client (`model.ts`, `host/config.ts`, `host/startup.ts`): backend union, OS/arch check, `/dev/kvm` only for `qemu`. Verify with `npm --prefix packages/client run verify`, including each rejection case.
- [ ] 6.2 Register `vz` in the conformance registry and harness (`NESTLET_TEST_BACKEND=vz`, aarch64 fixtures, raw disks, helper path), reporting network and forwarding as capability skips. Verify the default run is unchanged and `vz` without hardware fails early with the missing prerequisite, not silently.
- [ ] 6.3 Update `README.md` and `docs/runtime/README.md`: the `vz` backend section, helper build and signing, new configuration shapes, and an evidence table that lists only runs that happened (initially: none on macOS).
- [ ] 6.4 Run `bash scripts/test-verify.sh`, `bash scripts/verify.sh local`, strict OpenSpec validation and the ignored real-QEMU suite to show the QEMU backend is unchanged. Report what was not run.

## 7. Apple Silicon verification (requires hardware)

- [ ] 7.1 On an Apple Silicon Mac, build and sign the helper; boot the aarch64 fixture to guest readiness. Settle and record: kernel image format, console device name, that `nestlet.control` appears in the guest, minimum macOS version tested.
- [ ] 7.2 Run the VZ lifecycle and guest conformance cases and the OCI preparation path with raw clones; confirm independence of overlays and standalone export, and termination leaving no VM behind.
- [ ] 7.3 Record the run (backend, macOS version, hardware, fixture hashes, results) in the documentation evidence table; update the declared console or defaults if 7.1 changed them.
