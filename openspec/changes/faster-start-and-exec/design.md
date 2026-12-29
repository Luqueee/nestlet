# Design

## Context

See `proposal.md` for the motivation.

**Exec.** The loop in `platform/linux/process.rs` wakes on output, input, a stop request or a 20 ms sleep, and then checks for the exit with `waitid`. A process closes its output just before it becomes waitable, so the end of the output wakes the loop slightly too early. The check finds nothing and the loop sleeps 20 ms. That matches the two groups measured: about 1 ms and about 22 ms.

**Boot.** Median times of the QEMU command that Nestlet runs, without Nestlet (n=15; the phases do not add up exactly because each is a median):

| Phase | Median |
| --- | --- |
| QEMU start and SeaBIOS | 63 ms |
| Load and decompress the kernel | 119 ms |
| Kernel initialisation | 486 ms |
| Init and agent until ready | 1 ms |

Two causes explain most of the kernel phase:

| Kernel command line | Median saving against the interleaved baseline (n=17) |
| --- | --- |
| `quiet` | 241 ms |
| `initcall_blacklist=piix_init` | 154 ms |
| Both | 384 ms (699 to 315 ms) |

The machine has no serial port unless it has a network, yet the kernel is told to print to `ttyS0`. Slow writes to the missing port are the likely reason `quiet` helps; that was not traced. The QEMU `pc` machine always has an IDE controller, and the kernel waits while its driver probes empty ports.

**qemu-img.** An image start runs `qemu-img` ten times, for about 48 ms of work under tracing. `tool.rs` and `confined.rs` check for the exit every 10 ms.

## Goals / Non-Goals

**Goals:**

- Median `exec(['true'])` in a running image machine under 5 ms.
- Median time from the start call to ready for a cached image at least 300 ms lower than before, on the same computer.

**Non-Goals:**

- Reflinks for disk imports and snapshots, faster RAM snapshots, merging disk layers, and concurrency limits.
- Another machine type. `q35` was 259 to 293 ms slower, and the packaged QEMU has no `microvm`.
- Another kernel compression. It might recover part of 90 ms, but was not measured.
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

### Remove the IDE driver from the guest kernel

Disable `ATA_PIIX` for x86-64 in `scripts/guest/container.ts`, and fail the build if the final configuration still has it. Every Nestlet disk is virtio.

The measurement used the command line option instead. That option names a kernel function and is silently ignored if the function is renamed, while the build check cannot go stale. If the rebuilt kernel does not show the same saving, find out which driver claims the controller before anything else.

### Wait for the exit in `ManagedChild`

Add one method that returns the exit status or, at a deadline, nothing. Embedded children already have a pidfd and a bounded wait on it (`wait_ready`), so it reuses that. Other children keep the check, starting at 1 ms and doubling up to 10 ms, which needs no code per platform. `supervise` must keep reading stderr while it waits, so that a full pipe cannot block the tool.

## Risks / Trade-offs

- [A start failure has less kernel output to explain it] → errors and panics stay. A test boots a guest whose init is missing and expects the panic in the diagnostics where they exist today.
- [The IDE driver was used by something] → no code path attaches an IDE disk. The real-VM suite covers image, workspace and prepared disks.
- [Savings differ elsewhere] → all numbers come from one busy computer. macOS, Windows and machines with a network were not measured, so release notes state the computer and no general figure.
- [The new kernel changes the guest assets] → the usual host release procedure pins them.

## Migration Plan

Ship in the next host and engine release, then in the next SDK release. No stored data changes. Each of the four changes can be reverted alone.
