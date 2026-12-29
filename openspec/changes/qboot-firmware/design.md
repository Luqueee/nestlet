# Design

## Context

QEMU loads SeaBIOS (`bios-256k.bin`) unless `-bios` names another firmware. An installed host uses the QEMU of the distribution. The engine of the SDKs brings its own, and gives it a fixed list of sealed ROM files.

The trial replaced `bios-256k.bin` with qboot in a copy of the 0.7.11 engine, run as a host service. The ROM was the one of Arch Linux, and then our own build of the same upstream commit that QEMU uses, `8ca302e86d685fa05b16e2b208888243da319941`.

What worked the same with both firmwares: 1 to 8 vCPUs; 256 MiB to 6 GiB of memory; DNS, HTTPS and a published port; shared directories and named volumes; a disk snapshot, a stop and a restart; and power-off, reboot and panic inside the guest. A `docker:dind` machine that ran containers was tried with qboot only.

Our build is one `gcc` command in the image that already builds the kernel. It takes under a second, and two builds gave the same file.

## Goals / Non-Goals

**Goals:**

- The faster firmware on every Linux host, whatever QEMU it uses.

**Non-Goals:**

- System disk machines. They need UEFI.
- Windows hosts. qboot was not tried with the Windows Hypervisor Platform. The Windows archive carries the x86-64 guest files as they are, and its host does not use this one.
- An option to choose the firmware.

## Decisions

**qboot is a guest asset.** It belongs to the direct boot, like the kernel and the initramfs, and it already has a place to live: a verified, versioned directory that both kinds of host read. An installed QEMU gets its path in `-bios`. The QEMU of the SDK engine loads ROMs only from its sealed list and refuses a path, so there the verified file takes the place of `bios-256k.bin` in that list for a direct boot.

Alternative: the `qboot.rom` that comes with QEMU, added to the engine's list of ROMs. An installed host uses the distribution's QEMU, which may not bring the file, so it would need a search and a fallback to SeaBIOS, and two hosts could boot differently.

**No fallback.** A host already refuses to start without a guest asset. An engine also refuses a changed one; an installed host has their digests checked by `nestlet daemon install`, not at each start, and qboot follows the same rule. A machine that cannot boot with qboot is a bug to fix, not a case to hide.

**Built from source.** `guest:build` downloads the source of the pinned commit, checks its SHA-256 and compiles it with the pinned image, so the file can be reproduced like the kernel. The publication carries the source and the licence where it carries those of the kernel.

## Risks / Trade-offs

- [qboot is a small project with few changes] The commit is the one QEMU ships. It runs inside the machine, before the guest kernel, where SeaBIOS ran.
- [Memory snapshots depend on the firmware] The host refuses them for image machines, and system disk machines keep OVMF. A host also deletes them when it starts, so none passes from one version to another.
- [An old processor or another QEMU version behaves differently] The trial used one computer and QEMU 11.1.4. The tasks add the QEMU that Debian 13 packages.
- [The kernel is built again in CI] Once, on `main`, because the cache key covers the recipe. `guest:check` fails if the kernel changes.

## Migration Plan

It ships with the next host release and then the next SDK release. Machines that are running are not touched. To go back, revert the change and publish; there is no stored state.
