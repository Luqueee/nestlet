# Design

## Context

See `proposal.md` for the motivation.

**Exec.** The loop in `platform/linux/process.rs` wakes on output, input, a stop request or a 20 ms sleep, and then checks for the exit with `waitid`. A process closes its output just before it becomes waitable, so the end of the output wakes the loop slightly too early. The check finds nothing and the loop sleeps 20 ms. That matches the two groups measured: about 1 ms and about 22 ms.

**Boot.** The QEMU command that Nestlet runs was started without Nestlet, 30 times per kernel, interleaved, until the guest agent was ready. All kernels were built locally with the recipe of `scripts/guest/container.ts`:

| Kernel | Boot console | Median | p95 |
| --- | --- | --- | --- |
| Today's recipe | as today | 636 ms | 767 ms |
| Today's recipe | `quiet` | 445 ms | 569 ms |
| Without `ATA_PIIX` | `quiet` | 300 ms | 381 ms |
| Trimmed, gzip | `quiet` | 236 ms | 339 ms |
| Trimmed, zstd | `quiet` | 204 ms | 335 ms |
| **Trimmed, LZ4** | `quiet` | **185 ms** | 287 ms |

The machine has no serial port unless it has a network, yet the kernel is told to print to `ttyS0`. Slow writes to the missing port are the likely reason `quiet` helps; that was not traced. The QEMU `pc` machine always has an IDE controller, and the kernel waits while its driver probes empty ports. With a real serial port and a network device, `quiet` and the new kernel took 207 ms against 733 ms today (n=8).

A throwaway host with that kernel and `quiet` was then timed end to end, from the start call to ready, on a cached image:

| Machine | Today | New kernel and `quiet` | Also qboot |
| --- | --- | --- | --- |
| Without a network (n=20) | 687 ms | 241 ms | 190 ms |
| With a NAT network (n=8) | 963 ms | 257 ms | 219 ms |
| With a published port (n=8) | 945 ms | 254 ms | 222 ms |

**qemu-img.** With the engine of the SDKs, an image start runs `qemu-img` ten times, for about 48 ms of work under tracing. With a host service, a start from a cached image runs it twice. `tool.rs` and `confined.rs` check for the exit every 10 ms.

## Goals / Non-Goals

**Goals:**

- Median `exec(['true'])` in a running image machine under 5 ms.
- Median time from the start call to ready for a cached image at least 380 ms lower than before, on the same computer.

**Non-Goals:**

- Reflinks for disk imports and snapshots, faster RAM snapshots, merging disk layers, and concurrency limits.
- Another machine type. `q35` was 259 to 293 ms slower, and the packaged QEMU has no `microvm`.
- Another firmware. qboot saved about 50 ms more and broke nothing in the trial. It needs no kernel build, but it must be added to every pinned ROM list, to the sealed ROMs of the embedded engine and to the licence notices, and distribution packages of QEMU may lack it. It can follow on its own.
- The arm64 kernel of macOS hosts, which was not measured.
- Fewer `qemu-img` runs. They verify that no disk refers to a file outside its root.
- The macOS guest agent, which has its own 20 ms check, and polling elsewhere.

## Decisions

### Wake the exec loop with a pidfd

Open a pidfd for the child and add it to the `select!` as a readable `AsyncFd`, disabled once the exit has been seen. The child stays unreaped until the loop ends, as today, so its process group cannot be reused.

Keep the 20 ms tick. It also drives the kill, drain and confirmation deadlines, and it remains the fallback when `pidfd_open` fails, for example in a system machine with a kernel older than 5.3.

Alternatives: a shorter interval costs idle wakeups in every machine and still adds a delay. `SIGCHLD` needs a process-wide handler, and signals of several children merge into one.

### Add `quiet` to the command line of Linux direct boots

`quiet` leaves errors and panics on the console. It applies to both places in `lifecycle.rs` that build the command line, so QEMU and `vz` stay alike. `console=` stays: `/dev/console` needs a device, and the guest's init opens `/dev/ttyS0` itself to report a failed network, which `quiet` does not affect.

Alternative: dropping `console=` or using `8250.nr_uarts=0` saved about the same, but removes the console that reports a panic.

### Trim the guest kernel once

Building the kernel in CI takes long, so one build carries every change that proved worth it. For x86-64, `scripts/guest/container.ts` switches these options off:

- Storage: `ATA SCSI ISO9660_FS MD_AUTODETECT`
- Buses and input: `USB_SUPPORT PCCARD I2C HID_SUPPORT INPUT_KEYBOARD INPUT_MOUSE INPUT_JOYSTICK INPUT_TABLET INPUT_TOUCHSCREEN INPUT_MISC SERIO`
- Sound and graphics: `SOUND DRM AGP`
- Physical network: `WLAN WIRELESS ETHERNET NETCONSOLE`
- Power and platform: `HIBERNATION SUSPEND ACPI_AC ACPI_BATTERY ACPI_FAN ACPI_THERMAL ACPI_DOCK IOMMU_SUPPORT X86_PLATFORM_DEVICES MACINTOSH_DRIVERS NEW_LEDS WATCHDOG HWMON SERIAL_NONSTANDARD`
- Debugging: `DEBUG_WX BLK_DEV_IO_TRACE DEBUG_BOOT_PARAMS PROVIDE_OHCI1394_DMA_INIT EARLY_PRINTK_DBGP`

It replaces `KERNEL_GZIP` with `KERNEL_LZ4`, which needs the `lz4` package in the build container. `PTP_1588_CLOCK`, `PTP_1588_CLOCK_KVM` and `KCMP` join the required options: the first otherwise follows `ETHERNET` and the last follows `DRM`, although programs in a guest can use both. Without `DRM`, `KCMP` can only be set with `EXPERT`, which joins them too; in the configuration it changes no other feature.

The build fails if a required option is missing, as today, and also if one of the options above is still on. In the local build every option that Docker needs was still on, and moby's `check-config.sh` gave the same output as for today's kernel. Address space randomisation, read-only kernel memory, the stack protector and the CPU mitigations stay on.

Alternatives:

- Only `initcall_blacklist=piix_init` on the command line needs no kernel build and took 297 ms. It names a kernel function and is silently ignored if the function is renamed.
- zstd makes the file 4.3 MiB smaller, but boots about 19 ms slower.
- An uncompressed PVH kernel was only 8 ms faster, and needs a ROM that the engine does not ship.

### Wait for the exit in `ManagedChild`

Add one method that returns the exit status or, at a deadline, nothing. Embedded children already have a pidfd and a bounded wait on it (`wait_ready`), so it reuses that. Other children keep the check, starting at 1 ms and doubling up to 10 ms, which needs no code per platform. `supervise` must keep reading stderr while it waits, so that a full pipe cannot block the tool.

## Risks / Trade-offs

- [A start failure has less kernel output to explain it] → errors and panics stay. A test boots a guest whose init is missing and expects the panic in the diagnostics where they exist today.
- [A guest needs a removed driver] → machines only have virtio devices, so what is lost is ISO mounts, iSCSI and automatic MD assembly. The release notes and the runtime documentation say so.
- [Docker, virtiofs or snapshots break with the new kernel] → all three worked in the trial, which used the new kernel together with qboot on an installed-style host. The embedded engine and machines with a system disk were not tried. Task 2.3 repeats the checks with the final kernel before its digest is pinned.
- [Savings differ elsewhere] → all numbers come from one busy computer. macOS, Windows and machines with a network were not measured, so release notes state the computer and no general figure.
- [The new kernel changes the guest assets] → the usual host release procedure pins them.

## Migration Plan

Ship in the next host and engine release, then in the next SDK release. No stored data changes. Each of the four changes can be reverted alone.
