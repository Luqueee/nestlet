# Design

## Context

Phase 4 left `nestlet-vmm` with `Os::Linux` only (`#[non_exhaustive]`), `MachineSpec { platform, resources, boot: DirectBoot, disks, network }`, `Capabilities { platforms: &[Platform], console: &'static str, user_network }`, and a VZ backend that runs one signed Swift helper per machine with a flags-only interface (`--kernel --initramfs --cmdline --cpus --memory-mib --disk --control-socket`). `Host` accepts a backend that declares exactly one platform. The guest agent is `nestlet-agent` with a Linux-only `platform/` module; its control transport finds the `nestlet.control` virtio console port by name. Guest control v3 negotiates `Platform { Os, Arch }` and capabilities. Workspaces today are OCI-image-based; a macOS guest has no OCI image.

What phase 4 established on Apple M5 / macOS 27.2.1 and still holds: clones via `clonefile(2)` (`cp -c` silently copies fully), the framework rejects raw disks not a multiple of 512 bytes, clones inherit base permissions (forced to `0600`), an entropy device is needed, the agent needs blocking port I/O on threads.

Evidence that is **not** ours: Apple documents macOS guest install (`VZMacOSRestoreImage`, `VZMacPlatformConfiguration` with `hardwareModel`, `VZMacAuxiliaryStorage` and a machine identifier, `VZMacOSBootLoader`, `VZMacOSInstaller`). A third-party project (zyvorai/zyvor-fluxvm, `docs/macos.md`, M4 host, macOS 27.0.1 guest) reports a Darwin guest binding `AF_VSOCK`, a LaunchDaemon agent reachable from the host over vsock and surviving a power cycle, Setup Assistant needing a manual pass, one machine identifier per clone, and Apple allowing two concurrent macOS guests. It also reports that a memory restore needs an unlocked host login session (relevant to phase 6, not here). We treat all of it as hypotheses until reproduced on our Mac.

## Goals / Non-Goals

**Goals:**
- One macOS aarch64 guest per workspace instance, behind the existing backend contract, booting from a sealed user-supplied bundle and running guest-root commands through the unchanged control v3 protocol.
- Reuse phase-4 machinery (helper-per-VM, clone disks, runtime-owned control socket, conformance suite).
- A documented, scripted way to make a bundle, and hardware evidence for every claim.

**Non-Goals:**
- Anything in the proposal's out-of-scope list. In particular: no network, no save/restore, no host gRPC/CLI/TypeScript exposure, no OCI on macOS.
- Making bundle creation fully unattended.
- Supporting several guest OSes behind one backend instance.

## Decisions

**D0. A hardware spike gates the rest.** Before implementation beyond the platform model, section 1 of the tasks runs the hypotheses above on the Mac and records results in this file. Required outcomes: (a) a bundle installed from a restore image boots; (b) it runs headless with the helper as a background process; (c) a Darwin program can `connect` to a host vsock port that the helper listens on; (d) a LaunchDaemon starts it at boot with nobody logged in; (e) two clones of one disk run concurrently with different machine identifiers and a third is refused. If (c) or (d) fail there is no fallback transport in this change: the change is revised (not silently narrowed) before anything else is built.

**D1. Guest OS is a backend-instance setting, not a per-workspace one.** `{"kind":"vz","helper":…,"guest":"macos","bundle":…}`; default `linux`. Rationale: keeps the invariant that a backend declares one platform (no new platform-selection logic in `Host`), keeps existing configurations valid, and the bundle is a host-wide asset like kernel and initramfs. Alternative: both platforms declared and chosen per workspace — rejected: needs per-workspace asset selection and resource-model changes with no phase-5 benefit.

**D2. Boot enum in `MachineSpec`.** `Boot::Direct(DirectBoot)` and `Boot::MacOs(MacBoot { bundle, instance files })`; `Capabilities` declares supported boot kinds; `console` becomes `Option<&'static str>`. Alternative: a second `MachineSpec` type — rejected: every backend would need two launch paths in the trait. The helper interface grows `--boot macos` with `--hardware-model`, `--auxiliary`, `--machine-identifier`, `--disk` and `--vsock-port`; Linux flags are rejected in that mode and vice versa. Host-side argv is built from the typed enum, so a mixed description cannot be expressed.

**D3. Bundle = directory with manifest.** Files: `disk.img` (raw), `auxiliary.bin`, `hardware-model.bin`, `manifest.json` (version, SHA-256 per file, guest macOS build as informative text, agent SHA-256 as informative text). The host verifies the manifest and all digests before creating instance resources (cost: one pass over the disk per start; accepted for phase 5, a cached verification record is a later optimization and must not weaken the check). Instance files: `clonefile` of disk and auxiliary storage; the helper creates a fresh machine identifier per instance and writes it into the instance directory. The bundle directory is only read. Reuses the integrity idea of the earlier, reverted QEMU macOS work (manifest digests, fail-closed); none of its code is revived.

**D4. Control over vsock, guest-initiated.** The helper adds a `VZVirtioSocketDevice`, registers a listener for a fixed port, and on an accepted connection connects to the runtime control socket and copies bytes both ways (same unchanged-bytes rule as the console bridge). The Darwin agent connects out with retries; it does not need the host to be ready, matching the phase-4 invariant. Guest-initiated beats host-initiated because the host would have to poll `connect` until the agent listens. The runtime's readiness and negotiation code does not change.

**D5. Darwin agent is a new `platform/macos`.** The control v3 service layer (`service.rs`) stays shared; the platform layer provides transport (vsock `AF_VSOCK`, Darwin `sockaddr_vm`), process spawn (`posix_spawn`, pipes, process-group kill) and shutdown. Phase 5 advertises guest-root process execution only (D6). It is installed as a LaunchDaemon (root, `KeepAlive`) in the bundle by the bundle script, so it needs no login. The Darwin agent is built on the Mac (`aarch64-apple-darwin`); the Linux agents' reproducible-build pins do not apply, and the bundle manifest records the digest of what was installed.

**D6. Capability gating reuses v3 as is.** Add `OS_MACOS = 2` to the protocol `Os` enum (additive; v3 stays v3; an old runtime rejects the unknown OS, which is the intended failure). No existing capability value is repurposed; the runtime already rejects undeclared operations before issuing them (`guest-control`). The workspace lifecycle gains a non-OCI path: no preparation guest, no workspace/input disk; "workspace root" is simply never available.

**D7. Concurrency limit is Apple's, surfaced not enforced.** We do not count guests ourselves; the framework refuses the start and we report its reason (`macos-guest`). Avoids encoding a number we cannot guarantee across macOS versions.

**D8. Bundle creation is scripted, with first-boot setup done by the framework where it can.** `scripts/macos-bundle/`: (1) helper `install` subcommand: restore image path in, disk + auxiliary + hardware model out (restore-image acquisition is the user's: Apple's download, their terms); (2) first-boot account setup: on a macOS 27 host the framework's start options (`VZMacOSVirtualMachineStartOptions` with `VZMacGuestProvisioningOptions`: full name, user, password, automatic login, Remote Login) create the admin user with no one at a console (spike S2); on an older host an interactive pass with a window is the documented fallback; (3) an install script, run over SSH, that places the agent and its LaunchDaemon; (4) a seal script that stops the guest and writes the manifest. Rationale: the only step that is not deterministic is first-boot setup, and the framework now covers it; everything after is checkable.

## Spike results (tasks 1.1-1.5)

Run by hand on one host: Apple M5, macOS 27.2.1 (Xcode Swift toolchain), guest macOS 27.2.1 (build 26B131, restore image `UniversalMac_27.2.1_26B131_Restore.ipsw`, 25,595,954,706 bytes, SHA-1 `834e8fd6d68520b2cabf0dc66cea28c2fc1462df`). The probe was a throwaway single-file Swift program and a 30-line C client, neither committed. Everything here is one observation on that host and guest build unless a count is given.

| # | Hypothesis | Result |
| --- | --- | --- |
| S1 | A macOS guest installs from a restore image and boots | Yes. `VZMacOSInstaller` took about 2.5 minutes on a local image (64 GiB sparse disk, 25 GiB used after install; auxiliary storage and hardware model written beside it). The framework's catalog lookup (`fetchLatestSupported`) failed with `VZErrorDomain` 10001 on this host; the image URL came from Apple's public catalog XML (`mesu.apple.com/.../com_apple_macOSIPSW.xml`) instead. Restore-image acquisition therefore stays the user's task (see `macos-guest`, "Bundle preparation is out of band"). |
| S2 | First-boot setup can be done unattended | Yes on macOS 27: start options with `VZMacGuestProvisioningOptions` (user, password, Remote Login) gave a reachable guest with SSH open and the user logged in over SSH about 100 s after start. It did **not** take effect in a first boot with no graphics device (guest got a DHCP lease and answered ping, SSH stayed refused for 12+ minutes); with a graphics device configured and no window it worked. One run each: treat "graphics device needed for provisioning" as observed, not established. |
| S3 | Headless boot (no window, no graphics) | Yes for a provisioned disk: with no graphics device the guest booted and its LaunchDaemon connected about 10-15 s after `start`. `_windowserver` still ran and nobody was logged in (`who` empty). **Not tested:** whether a host login session is required (the Mac had a user session throughout) and whether the helper works as a background service with no session. Spec text claims only "no window". |
| S4 | Guest-initiated vsock to a host listener | Yes. Host: `VZVirtioSocketDevice.setSocketListener` on port 1024; guest: a C client with `socket(AF_VSOCK=40)`, Darwin `sockaddr_vm` {len, family, 16 reserved bits, port, CID=2} connected with no entitlement or driver, wrote a line and read the host's reply (`src=1025 dst=1024` on the host). With no listener on that port the guest's `connect` fails at once with `EAGAIN`; the retry loop kept trying and a later listener works (retry-until-connected confirmed by loop behaviour, not by timing). |
| S5 | LaunchDaemon at boot, nobody logged in | Yes. A root `RunAtLoad` LaunchDaemon in `/Library/LaunchDaemons` connected on its first try after a boot with nobody logged in, after a clean `shutdown -h now` from the guest (the probe exited with status 0 on "guest stopped"). |
| S6 | Clones, machine identifiers, concurrency | Clones with `cp -c -R` (APFS clone, `clonefile`) of the 25 GiB disk were instant. Fresh `VZMacMachineIdentifier` per clone gave different identifier bytes (checked by digest). Two guests ran concurrently; the third `start` failed with `VZErrorDomain` Code=6 "The maximum supported number of active virtual machines has been reached." (`NSLocalizedFailure`: "The number of virtual machines exceeds the limit."), and the first two were unaffected. |

Other findings that change the work:

- **Framework calls must run on the main queue.** Creating the VM in the installer's completion handler (a background queue) trapped with `SIGTRAP` and no message; dispatching to main fixed it. The helper's macOS mode needs the same discipline (task 4.1).
- **Clean guest shutdown ends the helper with status 0**, matching the helper-owns-the-VM behaviour for Linux.
- Scope of this evidence: no Darwin agent, no control protocol, no runtime, no conformance case has been run. Section 1 proves the platform pieces only.
- Not tested: macOS versions other than 27.2.1 on either side, FileVault state, other Macs, Apple's concurrency limit on other hosts.

Outcome: (c) and (d) held, so there is no revision of the transport or the agent start (D4, D5). D8 and the bundle-build risk were revised above.

## Risks / Trade-offs

- [vsock or LaunchDaemon autostart does not work as the third-party report says] → D0 spike before building; change revised, not narrowed.
- [macOS guest needs a graphics device or a host GUI session to boot] → spike (b); if a virtual display without a window is needed it is added and documented; a requirement for a logged-in host user would be recorded as a limit in the docs, not hidden.
- [Bundle verification reads tens of GB per start] → accepted now; measured and documented in the evidence table.
- [Guest macOS newer than host macOS is refused by the framework] → surfaced as the framework's diagnostics; no version floor claimed.
- [First-boot provisioning needs a graphics device (spike S2, one observation) and a macOS 27 host] → the bundle build attaches a graphics device (no window); the runtime boot does not need one (S3). Older hosts use the interactive fallback; only the documented build is claimed and the manifest records the guest build.
- [Only the one Mac (Apple M5, macOS 27.2.1) is available] → evidence is for that host and guest build only, as in phase 4.
- [Hardware-only verification; no CI runner] → hardware tasks are separate and reported as run or not run; CI covers unit tests (manifest verification, argv construction, capability gating) on any host.

## Migration Plan

Internal Rust API break (`MachineSpec.boot`, `Capabilities.console`) is migrated in one change across `nestlet-vmm`, `nestlet-runtime` and the QEMU and VZ backends; QEMU's command line is unchanged and covered by its existing argv tests. Wire: one additive enum value. Rollback: revert the change; no persisted data format changes (bundles are new files).

## Open Questions

- Exact manifest field names and bundle file names (no spec impact; settled in implementation).
- Whether the helper `install` subcommand lives in the helper or in a separate tool target of the same Swift package (no spec impact).
