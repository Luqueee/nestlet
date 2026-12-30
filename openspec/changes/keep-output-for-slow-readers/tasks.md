# Tasks

## 1. Agent

- [x] 1.1 In `crates/nestlet-agent/src/platform/linux/process.rs`, move the deadline while the event queue is full, up to 128 KiB read after the exit. Add unit tests for a client that pauses and for an endless background writer. Verify that the first fails without the change, that the second fails without the limit, and that `cargo test -p nestlet-agent` passes
  - Without the change the first test got 122,880 of 160,000 bytes and an output failure. Without the limit the second did not finish in 15 s. With the change the 55 agent tests passed.
- [x] 1.2 Rebuild and pin the x86-64 and aarch64 guest assets
  - Only `initramfs.cpio.gz` changed in both; `bun run guest:check` passed for both.

## 2. Verification

- [x] 2.1 With a real image machine on Linux, repeat the measurement of `proposal.md`: every size arrives complete with exit code 0. Verify also a process left in the background, with and without its output redirected, `exec -it`, and a client that disconnects while it is not reading
  - Alpine image machine with a four-second pause: 59 sizes from 2048 to 3904 KiB, which include the two that failed, arrived complete with exit code 0.
  - A background process with its output open was reported as before, also an endless writer with a slow client; with its output redirected the exit code was 7. `exec -it` kept the exit code, 50 MiB arrived complete to a fast client, 40 paused clients that were killed in two rounds left no process slot in use, and removing a machine with a paused client took 26 ms.
  - Not run on a macOS host, whose aarch64 guest runs the same agent source.
