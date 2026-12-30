## Why

A client that stops reading the output of its command can stop every other operation in the same machine. With four such clients, a new `nestlet exec` fails with `attachment failed` until one of them reads or disconnects (measured on Linux x86-64, host 0.7.13).

## What Changes

- The host no longer limits the output waiting on the connection to a machine's guest as a whole, only per process.
- At most 64 processes are attached to one machine at once. The next one is refused. This bounds what the host holds for unread output.

The guest agent does not change.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `guest-processes`: a client that does not read its output does not affect other operations in the machine, and the number of attached processes is limited.

## Impact

- `crates/nestlet-runtime/src/control.rs` and `host_grpc/machines/process.rs`.
- Host memory for unread output grows from 5 MiB to at most 192 MiB per machine, only while clients do not read.
- Input is not covered: two processes that do not read their standard input still block a machine. That needs a change to the guest agent.
