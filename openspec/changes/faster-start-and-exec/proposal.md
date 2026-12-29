# Proposal

## Why

Two waits that do no work dominate what a user of short commands and disposable machines sees. Measured with SDK 0.9.3 and its embedded engine 0.7.10 on one Linux x86-64 computer (KVM, btrfs, alpine, 1 vCPU, 512 MiB):

| Step | Median | Of it, avoidable |
| --- | --- | --- |
| `exec(['true'])` in a running machine | 22 ms, n=20 | about 20 ms. It takes about 1 ms when the exit is noticed at once |
| QEMU start until the guest agent is ready | 636 ms, n=30 | 450 ms, with a quiet boot console and a smaller guest kernel |
| Preparation before QEMU starts | 132 ms, n=20 | part of it: ten `qemu-img` runs, each noticed up to 10 ms late |

A command over an open SSH connection, or through the QEMU guest agent, took about 3.5 ms on the same computer.

## What Changes

- The Linux guest agent reports a command when it exits, instead of at its next 20 ms check.
- Linux guests booted directly from a kernel no longer write informational kernel messages to the boot console. Errors and panics still reach it, and `dmesg` in the guest still has everything.
- The x86-64 guest kernel loses the drivers of hardware that a machine never has, such as IDE, SCSI, USB, sound, graphics and physical network cards, and is compressed with LZ4. All of it goes into one kernel build.
- As a result, a guest can no longer mount ISO images, use iSCSI, or assemble MD RAID arrays at boot.
- The host continues as soon as `qemu-img` exits, instead of at its next 10 ms check.

Unchanged: the protocol, the SDK and CLI interfaces, the QEMU command, the virtual hardware, and how disks are verified.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `guest-processes`: a process result is reported when the process exits.
- `workspace-lifecycle`: the kernel of a direct boot reports only problems on its boot console.

## Impact

- `crates/nestlet-agent/src/platform/linux/process.rs`.
- `crates/nestlet-runtime/src/lifecycle.rs` and `tests/unit/lifecycle.rs`.
- `scripts/guest/container.ts`: a new x86-64 guest kernel, and so new guest assets at the next host release. The kernel file goes from 14.0 to 12.7 MiB.
- `crates/nestlet-vmm/src/spawner.rs`, `spawner/isolated.rs`, `tool.rs`, `qemu/image.rs` and `qemu/image/confined.rs`.
- Image machines get everything with the next host and engine release. A system machine gets the faster `exec` only when the agent inside its own disk is updated.
