# Proposal

## Why

A client that reads the output of `exec` or `run` slowly can lose the end of it, although the command finished well and left nothing running. When a command exits, the Linux guest agent allows one second for its output to end. That second also runs while the agent cannot forward output because the client is not reading, for example with `nestlet exec MACHINE cat big.log | less`.

Measured with host 0.7.13 on Linux x86-64, a client that waits four seconds before it reads, and 32 KiB steps of output size: 2912 KiB and 2944 KiB failed with `attachment lost` and exit code 1. The first lost its last 15,760 bytes; the second arrived whole and was still reported as failed. In both the exit status was lost.

## What Changes

- The second does not run while the client holds back output that the command wrote before it exited. The client gets all of it and the real exit status.
- The wait stays bounded: once 128 KiB have been read after the exit, which is the most a command can leave in its two pipes, the second runs as before. A process left in the background that writes without end does not keep `exec` open.

Unchanged: the protocol, the one-second limit when another process keeps the output open, and the end of a process whose client disconnects or whose machine stops.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `guest-processes`: a slow client receives the complete output of a command that has exited.

## Impact

- `crates/nestlet-agent/src/platform/linux/process.rs`. The agent of macOS guests does not hold output back for a slow client, so it does not change.
- New guest assets for x86-64 and aarch64, so users get it with the next host and engine release. A system machine gets it only when the agent inside its own disk is updated.
