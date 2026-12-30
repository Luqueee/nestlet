## Context

All RPCs of a machine share one HTTP/2 connection between the host and the guest agent. HTTP/2 counts unread data twice: against the window of its stream and against the window of the connection. hyper gives a client 2 MiB per stream and 5 MiB per connection. The host forwards an output event only when its own client takes it, so a paused client leaves up to 2 MiB unread on the guest connection. Three such streams use the whole connection window, and the guest can then send no `DATA` frame for any other RPC, including the start event of a new process.

The other direction is the same. A process that does not read its standard input leaves unread data on the agent's connection, where hyper gives a server 1 MiB per stream and 1 MiB per connection, so one or two such processes use the whole connection window and the host can send no `DATA` frame: no new process gets its start message. The host's own gRPC server has the same two values for the connection of a client.

The guest agent's limit of 32 processes does not bound the number of such streams. A process whose remaining output fits in its stream window ends and frees its place while the host still has not read it.

## Goals / Non-Goals

**Goals:** unread output and unread input never delay another RPC; bounded host and guest memory.

**Non-Goals:** updating the agent on existing system disks.

## Decisions

- Set the host's connection window to the largest value HTTP/2 allows (2^31-1). Each stream's own window of 2 MiB stays, so a paused client still stops its process, and throughput does not change. A larger finite window only moves the number of paused clients at which the machine blocks.
- Limit attached processes per machine to 64: the 32 the guest runs and as many that ended with unread output. One limit in `Procs::register` covers `RunMachineProcess` and the primary workload.
- Give the agent's server and the host's server the same largest connection window.
- Lower the stream window of the agent's server to 256 KiB. The connection window no longer bounds what the guest holds, so the stream windows do, and a machine may have little memory. Measured with 31 processes that do not read: the agent's resident memory grows by 44 MiB with 1 MiB windows, by 21 MiB with 512 KiB and by 13 MiB with 256 KiB. A machine created with 96 MiB, which has 34 MiB available with 31 idle processes, stops answering with 1 MiB windows and keeps working with 256 KiB. A machine of 64 MiB cannot run 31 processes at all.
- Keep the stream window of the host's server at 1 MiB.

Throughput of standard input does not change with 256 KiB (300 MB in 0.29 to 0.31 s, as before). `nestlet cp` of 300 MB into a machine, where the guest writes to disk, takes 0.36 to 0.40 s instead of 0.29 to 0.31 s (0.35 s with 512 KiB).

Alternatives: one connection per process is not possible on the single control port without a new multiplexing layer. Reading output into a host buffer would remove backpressure or need a second bound.

## Risks / Trade-offs

- [Memory] Unread output can take up to 64 x 2 MiB = 128 MiB per machine for attached processes, and 32 x 2 MiB = 64 MiB for processes observed through the embedded API. Before, 5 MiB.
- [Memory] Unread input takes up to 32 x 256 KiB = 8 MiB in the guest. A call that the agent refuses holds its window only until it is answered. On the host, unread input takes about 1 MiB per attached process in the server stream window, plus the message being forwarded.
- [Old agents] The agent is part of the initramfs, and of the disk of a system machine. A system machine keeps its agent until it is updated.
- [Limit] The 65th attached process is refused with `RESOURCE_EXHAUSTED`. Before, the machine stopped answering at about four paused clients.
