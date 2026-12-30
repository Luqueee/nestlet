# Design

## Context

For `exec` and `run`, the agent stops reading the pipes of a process while its event queue is full, so a slow client slows the process down instead of losing data. After the process exits, the agent waits `DRAIN` (one second) for both pipes to end and then reports incomplete output. Up to 64 KiB per pipe can still be unread at that moment, and nothing reads them while the queue is full.

## Decisions

**Move the deadline while the queue is full.** On each turn of the loop, at most 20 ms apart, an exited process whose queue is full gets a new deadline one second away. When the client reads again, the agent has a whole second to forward the rest.

**Stop moving it after 128 KiB.** A pipe delivers bytes in order, so what the command wrote comes out before anything another process writes later. A command can leave at most what its two pipes hold, 64 KiB each. Past that amount, the deadline stands. Without this limit, a slow client and a background process that writes without end would never finish.

**Do not move it once the process is being stopped.** A client that disconnects, a stop request and a machine that stops end the process in the same time as before.

Rejected: a longer fixed limit, because a pager can be paused for any length of time and every command that leaves a process in the background would wait longer; asking the kernel how much each pipe holds (`FIONREAD`), because a terminal keeps part of its output outside that count.

## Out of scope

All processes of a machine share one connection between the host and the agent. When about eight clients of one machine stop reading with their output pending, a new `exec` in it fails with `attachment failed` until one of them reads or leaves. Host 0.7.13 does the same, and this change does not alter it.

## Risks

- A client that never reads and never disconnects keeps the process entry, one of 32, after the command exits, for as long as it stays connected. The same client already keeps it while the command runs.
- A command that enlarges its pipes with `F_SETPIPE_SZ` can leave more than 128 KiB. The rest can then be lost as before, with the same error.
- Both pipes share the 128 KiB. A background process that writes to one of them can use up part of it while output of the command waits in the other. Counting each pipe on its own would leave no limit when the other pipe stays open and silent.
