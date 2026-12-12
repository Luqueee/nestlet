# macOS guests (Intel) on Linux with QEMU/KVM

Experimental. Verified on one machine only (see "Evidence"). Nothing here distributes macOS or makes any statement about Apple's licence terms for virtual machines; whether you may run macOS in a VM on your hardware is your responsibility.

A workspace starts from an **image bundle**: a directory with a verified manifest, a raw base disk, a qcow2 "golden" layer and a saved memory state of a booted guest that already runs the Nestlet agent. `Workspace::start_macos` restores that state into a private overlay, opens a control session over the guest's serial port and sets the guest clock. Building the bundle is a manual, one-time, human-attended procedure (about 30 minutes for the install itself); starting a workspace from it takes a few seconds.

## Host preconditions

- Linux x86-64 with `/dev/kvm` usable by your user and QEMU (the lab used 11.1.4). A memory state only restores with the QEMU build it was saved with; the manifest records it.
- `kvm.ignore_msrs=Y` (`echo Y | sudo tee /sys/module/kvm/parameters/ignore_msrs`). Nestlet checks it and fails with a message; it never changes host settings. It does not persist across reboots.
- About 8 GB of free memory for a 6 GiB guest, plus disk: a bundle is roughly 19 GB of disk, 6.5 GB of memory state and a few hundred MB of firmware and loader.
- The lab CPU model is `Skylake-Client,-hle,-rtm,kvm=on,vendor=GenuineIntel,vmware-cpuid-freq=on,+ssse3,+sse4.2,+popcnt,+avx,+aes,+xsave,+xsaveopt,check`. `Haswell-noTSX` reset the guest at kernel handoff on the lab host.

## Building a bundle (manual)

1. Install macOS into a qcow2 disk with a QEMU/OpenCore setup such as OSX-KVM (UEFI, OpenCore on a separate SATA disk, `isa-applesmc`, SATA root disk). You accept Apple's terms yourself.
2. Enable Remote Login if you want SSH for the next steps. The agent runs as root.
3. Cross-build the agent: `cargo build --release -p nestlet-agent --target x86_64-apple-darwin` (the lab linked with `zig cc -target x86_64-macos` and a stub `libiconv.tbd`; no Apple SDK was used).
4. Copy the binary and the two files in this directory into the guest and run `sudo sh install-agent.sh ./nestlet-agent ./dev.nestlet.agent.plist`. It installs the binary to `/usr/local/libexec`, the LaunchDaemon to `/Library/LaunchDaemons` and bootstraps it. In the lab the unsigned binary ran under launchd without Gatekeeper intervention (SIP enabled); other macOS versions are untested.
5. Compact: with `discard=unmap,detect-zeroes=unmap` on the disk, write zeros over the free space in the guest, delete them, shut down, then `qemu-img convert -O raw` the overlay chain into the base. (30 GB became about 19 GB.)
6. Run the boot check before publishing a bundle: `python3 docs/macos/boot-check.py --qemu qemu-system-x86_64 --disk DISK --disk-format qcow2|raw --loader oc.raw --code OVMF_CODE.fd --vars VARS.fd --smc-osk OSK`. It cold-boots a throwaway overlay with the machine definition Nestlet uses, requires OpenCore's picker to list macOS, selects it and requires the agent's `NESTLET_READY_V1` over the serial link; exit 0 only if both pass. Do not write the manifest otherwise: in one lab run a flat qcow2 of identical content did not list macOS and the cause was not found; raw booted every time. The picker is recognised by a bitmap of OpenCore's default theme at 1280x800 (another theme gives a false FAIL, not a false PASS); it was validated with QEMU 11.1.4 and one bundle only, and it does not check free memory.
7. Save the memory state at the point you want workspaces to start from: pause the machine, enable `mapped-ram` and `multifd`, `migrate` to a `file:` URI. The machine must be the one Nestlet launches (same devices, memory, vCPUs, CPU model, firmware variables). Copy the overlay and the firmware variables after the pause.
8. Make the golden layer's backing path relative (`qemu-img rebase -u -b base.raw -F raw golden.qcow2`) and write `manifest.json` with sizes and SHA-256 of every file (schema: `Manifest` in `crates/nestlet-runtime/src/macos_bundle.rs`; `smc_osk` is the SMC key the guest needs, supplied by you). Files must be regular files; symbolic links are rejected.
9. Run `Bundle::verify_hashes` once when installing; starting a workspace checks paths, types and sizes only, because hashing the 64 GiB base takes about 30 s.

## Starting

`Workspace::start_macos(MacosConfig { backend: QemuBackend::new(..).with_macos(), bundle, qemu_version, .. })`. A bundle without a memory state is rejected; an unattended cold boot is not supported (OpenCore's default entry is not macOS in the lab setup). Through the host service: add `"macos_bundles": {"<id>": "/abs/bundle/dir"}` to the host JSON and call `StartMacos` (TypeScript: `client.acquireMacos`). The command runs as root in the guest, its output is discarded and its exit status is reported; there is no network or TCP endpoint.

## Evidence

All numbers: AMD Ryzen 7 9700X, Linux 7.3.8, QEMU 11.1.4, macOS Sonoma 14.8.9, 4 vCPU, 6 GiB, page cache evicted for the state, 7 to 16 GB of free memory. They are not guarantees.

| Measurement | Value |
| --- | --- |
| `start_macos` returns with control negotiated and clock set | 2.8 to 3.3 s (3 runs) |
| Earlier restore tests through the backend, to first agent reply | 2.7 to 4.2 s (8 runs) |
| Guest clock behind the host right after restore | 72 to 96 s (4 runs), corrected by `SetClock` |
| Serial control channel throughput | about 61 KiB/s host to guest, 60 to 110 KiB/s guest to host |
| Agent restarted by launchd after being killed | 0.02 s (1 run) |

Known limits: the control channel is slow and is not meant for bulk data; a connection open at save time does not survive a restore (the link layer opens a new session); the agent is unsigned, runs as root and enforces no isolation; HTTPS from the guest to one test host reset connections in cold boots as well, cause not found.
