# Tasks

## 1. Prompt exec

- [x] 1.1 In `crates/nestlet-agent/src/platform/linux/process.rs`, wake the loop with a pidfd of the child, and keep the 20 ms tick for deadlines and as the fallback. Add unit tests with a long tick: a command that exits at once, one that closes its output and exits later with a non-zero status, and one without a pidfd. Verify that the first two fail before the change and that `cargo test -p nestlet-agent` passes after it
  - With the pidfd stubbed out the first two tests failed; with it, the 53 agent tests passed.
- [x] 1.2 With a real image machine, run `exec(['true'])` 40 times before and after. Record the medians in the pull request; the goal is under 5 ms. Verify also `exec -it`, a stopped long command, and 1 MiB of output
  - Alpine image machine, medians of 40, before and after: installed host 22.4 ms and 1.3 ms, embedded engine 22.0 ms and 1.0 ms. `exec -it` was run with the CLI on the host; the stopped command and 1 MiB of output on both.

## 2. Faster boot

- [x] 2.1 Add `quiet` in both places of `crates/nestlet-runtime/src/lifecycle.rs` that build the command line, and update the assertions in `tests/unit/lifecycle.rs`. Verify with `cargo test -p nestlet-runtime`
  - `cargo test -p nestlet-runtime` passed.
- [x] 2.2 Apply the kernel options of `design.md` to the x86-64 recipe in `scripts/guest/container.ts`, install `lz4` in the build container, and fail the build when a removed option is on or a required one is off. Verify with one local `bun run guest:build`, and that a wrong option stops it
  - A removed option that stayed on (`CRC32`, added to the list in a temporary copy) stopped the build before compiling.
- [x] 2.3 Before pinning the new kernel, verify on it with real machines, on the host and on the embedded engine: Docker Engine in an image machine pulls and runs a container, a shared directory, a disk snapshot and a start from it, a published port, power-off, and `dmesg` without errors. Verify also that a kernel panic and a failed guest network still reach the host as they do today
  - The embedded engine was the published 0.7.10 engine with the addon and guest assets of this tree and its digests rewritten. `dmesg` has no error that the former kernel did not log. The failed network was reported by the host as before. A panic at boot shows as `readiness channel disconnected` before and after: the host keeps no console text for these machines. Both boot failures were run on the installed host only.
- [x] 2.4 Time 20 starts of a cached image before and after, interleaved, without and with a network. Record the medians in the pull request; the goal is 380 ms less without a network
  - 20 starts, medians before and after. Installed host: 665 ms and 222 ms without a network, 881 ms and 277 ms with one. Embedded engine: 764 ms and 319 ms, 964 ms and 358 ms.
- [x] 2.5 Pin the kernel with `bun run guest:pin` as the last commit of the group, so that CI builds it once. Verify with `bun run guest:check`
  - `guest:check` matched for x86-64 and aarch64; the aarch64 kernel is unchanged.
- [x] 2.6 In `docs/runtime/README.md`, say which hardware support the guest kernel leaves out, and correct any promise of a full boot log or the former kernel configuration there and in `docs/development/README.md`. Verify with the checks in `README.md`
  - The docs are written. `bun run check` did not run locally; the pull request runs its steps.

## 3. Prompt `qemu-img`

- [x] 3.1 Add the bounded wait to `ManagedChild` and use it in `tool.rs` and `qemu/image/confined.rs`, keeping the timeout, kill and cleanup outcomes. Verify with the existing timeout and cleanup tests, plus one tool that writes more stderr than a pipe holds, through `cargo test -p nestlet-vmm`
  - `cargo test -p nestlet-vmm` passed, with the new wait on host and embedded children and a tool writing 200 KiB of stderr; so did the four tests that need `qemu-img`.
- [x] 3.2 Time the start call until the QEMU process exists, 20 samples before and after, and record the medians in the pull request
  - Alpine image, 20 samples each, interleaved, on a busy computer; medians before and after. Foreground host, two `qemu-img` runs per cached start: 66 ms and 58 ms to QEMU, 443 ms and 465 ms to ready. Embedded engine, ten runs: 217 ms and 113 ms to QEMU, 796 ms and 579 ms to ready.

## 4. Integration

- [x] 4.1 Run the checks in `README.md` and `cd scripts && bun run test:vm` on Linux with KVM, and `npm run test:embedded` in `sdks/typescript`. Record what ran in the pull request, because CI does not boot these machines
  - The checks passed in the `verify` run of `main` at `0634ae7`. `test:vm` passed its five cases with the kernel and agent of 0.7.13, after two outdated test inputs were corrected. `test:embedded` with the published 0.7.12 engine: 3 passed, 1 skipped (it needs a system disk).

## Workflow follow-up

- Measure a start on macOS and Windows after the host release, before stating any figure for them.
- Archive the change and sync `guest-processes` and `workspace-lifecycle`.
