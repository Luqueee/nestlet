## Context

All RPCs of a machine share one HTTP/2 connection between the host and the guest agent. HTTP/2 counts unread data twice: against the window of its stream and against the window of the connection. hyper gives a client 2 MiB per stream and 5 MiB per connection. The host forwards an output event only when its own client takes it, so a paused client leaves up to 2 MiB unread on the guest connection. Three such streams use the whole connection window, and the guest can then send no `DATA` frame for any other RPC, including the start event of a new process.

The guest agent's limit of 32 processes does not bound the number of such streams. A process whose remaining output fits in its stream window ends and frees its place while the host still has not read it.

## Goals / Non-Goals

**Goals:** unread output never delays another RPC; bounded host memory; no change to the guest agent.

**Non-Goals:** blocked standard input, where the guest agent is the receiver and sets the windows.

## Decisions

- Set the host's connection window to the largest value HTTP/2 allows (2^31-1). Each stream's own window of 2 MiB stays, so a paused client still stops its process, and throughput does not change. A larger finite window only moves the number of paused clients at which the machine blocks.
- Limit attached processes per machine to 64: the 32 the guest runs and as many that ended with unread output. One limit in `Procs::register` covers `RunMachineProcess` and the primary workload.

Alternatives: one connection per process is not possible on the single control port without a new multiplexing layer. Reading output into a host buffer would remove backpressure or need a second bound.

## Risks / Trade-offs

- [Memory] Unread output can take up to 64 x 2 MiB = 128 MiB per machine for attached processes, and 32 x 2 MiB = 64 MiB for processes observed through the embedded API. Before, 5 MiB.
- [Limit] The 65th attached process is refused with `RESOURCE_EXHAUSTED`. Before, the machine stopped answering at about four paused clients.
