# Tasks

## 1. Verify the unmeasured assumptions first (lab, no repository code)

- [x] 1.1 Boot macOS from a qcow2 overlay over the compacted raw base (`backing_fmt=raw`): 3 of 3 boots list macOS, Enter to SSH 18.7-19.3 s, `qemu-img check` clean (lab notes `NOTES-task1.md`).
- [x] 1.2 Save and restore a memory state on that base: 5 restores, 4.9-5.6 s to running under host load, 3.3-3.9 s in a quiet-host A/B (3 runs); first SSH reply only, not a serial reply (serial reply is task 1.4).
- [x] 1.3 Re-measure host to guest serial throughput with a framed minimal agent: chosen 1,024 B frames, window 1 (1 MiB, 5 of 5 lossless, about 61 KiB/s). Stall root cause not found (lab notes `NOTES-task13-14.md`).
- [x] 1.4 Measure serial behavior across a restore: idle and mid-frame, 3 runs each; new connection answers without guest action; interrupted frame needs host retransmission.
- [x] 1.6 Locate where the bytes of the 32 KiB burst are lost: guest raw byte counts show real loss (not a parser wait); an extra host byte, a guest write or guest read/ioctl did not recover the tail (3 runs each); QEMU's socket queue was empty after later bursts. Drop layer unknown; no fix found. Windows above 1 and frames of 2048 B failed; 1536 B window 1 and 896 B window 2 were lossless without a clear speed gain. Alternate UART devices not tested (host memory below threshold). Keep 1,024 B, window 1, with checksum and timeout (`NOTES-task16.md`).
- [x] 1.5 Investigate why the flat qcow2 did not list macOS in the OpenCore picker: not reproduced with four regenerated files (1536 and 6144 MiB), original lost; recorded in the lab notes. Remaining mitigation: the bundle build boot check (task 3.3).

## 2. Backend contract

- [x] 2.1 Add `Os::MacOs`, `Platform::MACOS_X86_64` and its `Display`; update every exhaustive match with `lsp` references first.
- [x] 2.2 Replace `MachineSpec.boot: DirectBoot` with `Boot { Direct, Uefi, Restore }`; migrate the Linux QEMU backend and tests with no behavior change.
- [x] 2.3 Add `DiskFormat` use for a raw read-only base plus a qcow2 overlay to `DiskStore`.

## 3. Bundle

- [x] 3.1 Define the manifest (`manifest.json`, versioned) and a verifier with hash and size checks and the compatibility key.
- [x] 3.2 Unit tests: corrupted file, truncated and missing file, symlink, path escape, shared path, unknown field, QEMU version mismatch, memory state without golden overlay (`crates/nestlet-runtime/src/macos_bundle.rs`; not yet run on a real lab bundle).
- [x] 3.3 Document and script the end-of-build boot check (picker lists macOS, guest answers) that gates writing the manifest: `docs/macos/boot-check.py`. Lab: exit 0 in 28 s on the lab bundle (picker 3.3 s, agent 24.5 s after Enter); exit 1 in 31 s on an empty disk. Not verified: other themes, resolutions, QEMU versions, or a bootable disk without the agent.

## 4. macOS QEMU backend

- [x] 4.1 Build the command line (q35, `isa-applesmc`, OVMF pflash, OpenCore, SATA disks, user networking, `isa-serial`) from the machine spec; no hard-coded lab paths.
- [x] 4.2 Implement cold boot launch (command line only, unit-tested) and restore launch over QMP (`mapped-ram`, `multifd`, `direct-io`). Verified with real lab states through the backend: `b1` restores and reports running (about 3.3 to 4.6 s to `launch` returning); the `b2` idle state answered a framed ping with a sequence number never sent before (first reply 2.7 to 3.5 s after launch, 4 runs). Not verified: an unattended cold boot (the lab's OpenCore picker needs Enter on the macOS entry; the bundle build must set the default entry and a timeout).
- [x] 4.5 Clock correction after restore: the additive `SetClock` RPC (task 5.2) sets the guest clock; verified in the end-to-end lab test (guest 72 to 96 s behind before, 0 s off after).
- [x] 4.3 Check `/dev/kvm` and `kvm.ignore_msrs` before launch with actionable errors.
- [x] 4.4 Process ownership, termination and cleanup equal to the Linux backend.

## 5. Darwin agent

- [x] 5.1 Implement `nestlet.control.v3` over `/dev/cu.serial*` via the `nestlet_protocol::link` layer (stuffed frames, stop-and-wait, session reset after resume), `serial_link::bridge` on the host, and guest-root processes. Verified end to end in the lab (4 of 4 restores: READY and negotiation 3.3 to 4.2 s after launch, `id -un` as root, clock set). That run started the agent by hand over SSH; launchd start is task 5.3. The agent is not signed or notarized.
- [x] 5.2 Implement the clock-set command and the platform report (`macos`, `x86_64`).
- [x] 5.3 Document how the agent is installed into the bundle during the manual image build; do not install it from the runtime. `docs/macos/` holds the LaunchDaemon plist and install script. Lab proof: after a cold boot the agent ran under launchd as root with no manual start, answered a serial ping, was restarted by launchd in 0.02 s after a kill; Gatekeeper logged `exec allowed` for the unsigned binary. A clean `shutdown -r` and a quarantined binary were not exercised.

## 6. Runtime and client wiring

- [x] 6.1 Library entry point: `Workspace::start_macos(MacosConfig)` rejects a backend without `macos/x86_64`, a bundle that fails its checks, a QEMU build that differs from the manifest and a bundle without a memory state, all before any resource exists; it restores into a private overlay, bridges the serial link, negotiates control and sets the guest clock. Verified with a real bundle: ready in 2.8 to 3.3 s (3 runs), command run, guest clock within 3 s of the host.
- [x] 6.2 `StartMacos` RPC in `nestlet.host.v1`, host JSON `macos_bundles` (id to bundle directory; non-empty enables macOS and requires the QEMU build to match), `Host::with_macos`/`start_macos`, and TS `NestletClient.acquireMacos`. Verified: a real bundle through `Service`+`RuntimeDriver` ran `id -un` as root (exit 0, workspace released, 4.3 s total); client tested against fake servers only, not the Rust host.

## 7. Conformance and evidence

- [x] 7.1 macOS case in the conformance suite (`tests/conformance/macos.rs`, test `macos_conformance`, ignored, skipped without `NESTLET_MACOS_BUNDLE`): command as root, clock within 3 s, a second workspace does not see the first one's write, stop removes the directory, bundle files unchanged. Passed once on the lab bundle (6.7 s for two restores).
- [x] 7.2 Run on the lab host and write the measured table with its conditions into the docs (`docs/macos/README.md`).
- [x] 7.3 Run `openspec validate --all --strict`, `cargo fmt --check`, `cargo clippy`, and the existing Linux tests; report failures and what was not run.

## 8. Documentation

- [x] 8.1 Document the manual image build, compaction, bundle layout and host preconditions without compliance or support claims (`docs/macos/README.md`).
