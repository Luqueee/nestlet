# Tasks

## 1. Prompt exec

- [ ] 1.1 In `crates/nestlet-agent/src/platform/linux/process.rs`, wake the loop with a pidfd of the child, and keep the 20 ms tick for deadlines and as the fallback. Add unit tests with a long tick: a command that exits at once, one that closes its output and exits later with a non-zero status, and one without a pidfd. Verify that the first two fail before the change and that `cargo test -p nestlet-agent` passes after it
- [ ] 1.2 With a real image machine, run `exec(['true'])` 40 times before and after. Record the medians in the pull request; the goal is under 5 ms. Verify also `exec -it`, a stopped long command, and 1 MiB of output

## 2. Faster boot

- [ ] 2.1 Add `quiet` in both places of `crates/nestlet-runtime/src/lifecycle.rs` that build the command line, and update the assertions in `tests/unit/lifecycle.rs`. Verify with `cargo test -p nestlet-runtime`
- [ ] 2.2 Apply the kernel options of `design.md` to the x86-64 recipe in `scripts/guest/container.ts`, install `lz4` in the build container, and fail the build when a removed option is on or a required one is off. Verify with one local `bun run guest:build`, and that a wrong option stops it
- [ ] 2.3 Before pinning the new kernel, verify on it with real machines, on the host and on the embedded engine: Docker Engine in an image machine pulls and runs a container, a shared directory, a disk snapshot and a start from it, a published port, power-off, and `dmesg` without errors. Verify also that a kernel panic and a failed guest network still reach the host as they do today
- [ ] 2.4 Time 20 starts of a cached image before and after, interleaved, without and with a network. Record the medians in the pull request; the goal is 380 ms less without a network
- [ ] 2.5 Pin the kernel with `bun run guest:pin` as the last commit of the group, so that CI builds it once. Verify with `bun run guest:check`
- [ ] 2.6 In `docs/runtime/README.md`, say which hardware support the guest kernel leaves out, and correct any promise of a full boot log or the former kernel configuration there and in `docs/development/README.md`. Verify with the checks in `README.md`

## 3. Prompt `qemu-img`

- [ ] 3.1 Add the bounded wait to `ManagedChild` and use it in `tool.rs` and `qemu/image/confined.rs`, keeping the timeout, kill and cleanup outcomes. Verify with the existing timeout and cleanup tests, plus one tool that writes more stderr than a pipe holds, through `cargo test -p nestlet-vmm`
- [ ] 3.2 Time the start call until the QEMU process exists, 20 samples before and after, and record the medians in the pull request

## 4. Integration

- [ ] 4.1 Run the checks in `README.md` and `cd scripts && bun run test:vm` on Linux with KVM, and `npm run test:embedded` in `sdks/typescript`. Record what ran in the pull request, because CI does not boot these machines

## Workflow follow-up

- Measure a start on macOS and Windows after the host release, before stating any figure for them.
- Archive the change and sync `guest-processes` and `workspace-lifecycle`.
