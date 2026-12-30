## Why

A client that stops reading the output of its command can stop every other operation in the same machine. With four such clients, a new `nestlet exec` fails with `attachment failed` until one of them reads or disconnects. Two processes that do not read their standard input do the same (both measured on Linux x86-64, host 0.7.13).

## What Changes

- The host no longer limits the output waiting on the connection to a machine's guest as a whole, only per process.
- At most 64 processes are attached to one machine at once. The next one is refused. This bounds what the host holds for unread output.
- The guest agent no longer limits the unread input on its connection to the host as a whole, only per process, and takes 256 KiB of it per process instead of 1 MiB.
- The host does the same for its clients: input that a process does not read no longer stops the other calls of the connection that sends it. An SDK uses one connection for all its calls.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `guest-processes`: a client that does not read its output, or a process that does not read its input, does not affect other operations, and the number of attached processes is limited.

## Impact

- `crates/nestlet-runtime/src/control.rs`, `host_grpc/serve.rs` and `host_grpc/machines/process.rs`.
- `crates/nestlet-agent/src/service.rs`, so new guest initramfs images and their digests in `guest-assets.json`.
- Host memory for unread output grows from 5 MiB to at most 192 MiB per machine, only while clients do not read.
- Guest memory for unread input is at most 8 MiB with 32 processes. Before, 1 MiB.
- A machine that boots from its own system disk keeps the agent on that disk until the agent is updated. A new host runs it as before: unread input can still block that machine.
- `nestlet cp` of a 300 MB file into a machine took 0.37 s instead of 0.30 s.
