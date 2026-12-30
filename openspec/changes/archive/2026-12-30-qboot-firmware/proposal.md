# Proposal

## Why

A machine that starts directly from the guest kernel spends about 50 ms in SeaBIOS, looking for boot devices and option ROMs that it never uses. qboot is a small firmware, made for QEMU, that only loads a Linux kernel.

Measured on one Linux x86-64 computer (KVM) with the published 0.7.11 engine and a host service, alpine, starts interleaved, median of n=25 (quartiles):

| Machine | SeaBIOS | qboot |
| --- | --- | --- |
| 1 vCPU, 512 MiB, no network | 231 ms (226 to 247) | 186 ms (176 to 191) |
| 1 vCPU, 512 MiB, NAT network | 277 ms (270 to 289) | 220 ms (216 to 236) |
| 4 vCPUs, 4 GiB, no network | 232 ms (222 to 247) | 182 ms (176 to 197) |

## What Changes

- On Linux hosts, machines that start directly from the guest kernel use qboot. It applies to image machines and workspaces, with a host service and with the engine of the SDKs.
- qboot becomes a fifth x86-64 guest asset, `qboot.rom` (64 KiB), built from pinned source next to the kernel, and verified, installed and published in the same way.

Unchanged: machines with a system disk, which boot with OVMF; Windows and macOS hosts; the protocol, the SDK and CLI interfaces, and the configuration.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `vm-backends`: a direct Linux boot on a Linux host uses the firmware of the guest assets.
- `host-installation`: release provenance covers every guest asset, not four.

## Impact

- `scripts/guest/`: build, manifest and pin of the new file. Touching the recipe makes CI build the kernel again once on `main`; its digest must not change.
- `crates/nestlet-runtime`: `guest-assets.json`, the lists of guest files in `install.rs` and `verified_engine.rs`, and their tests.
- `crates/nestlet-vmm/src/qemu/launch.rs` and `confined_launch.rs`: one QEMU argument and one more sealed file.
- `scripts/engine/pack.ts`, `scripts/release/windows-archive.ts` and `.github/workflows/guest-assets.yml`: the file, its GPL-2.0 licence and its source.
- `docs/runtime/README.md` and `docs/development/README.md`.
- It needs a new host release and then a new SDK release.
