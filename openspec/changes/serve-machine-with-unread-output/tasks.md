## 1. Host

- [x] 1.1 Set the connection window of the guest channel
- [x] 1.2 Limit the processes attached to one machine to 64
- [x] 1.3 Tests: unread output streams against a stub guest, and the limit

## 2. Evidence (Linux x86-64, QEMU with KVM, guest 0.7.13, release build)

- [x] 2.1 Cause. h2 0.4.21 `proto/streams/recv.rs`: `recv_data` takes each frame from the connection window (`consume_connection_window`), and it comes back only when the application releases it or drops the stream. hyper 1.13.1 `proto/h2/client.rs:48-49`: 5 MiB per connection, 2 MiB per stream. tonic 0.12.3 keeps both unless the endpoint sets them.
- [x] 2.2 Changing only the host's connection window removes the failure
- [x] 2.3 `unread_process_output_does_not_stop_other_operations_and_stays_bounded` fails without the window (`a new process's output never arrived`) and passes with it
- [x] 2.4 Before: 4 paused clients of 2,981,888 bytes, a new `exec` answers; 8, or 4 of 100,000,000 bytes, `attachment failed` after 10 s. `rm -f` with 3 paused clients takes 5.0 s
- [x] 2.5 After: with 31 paused clients of either size, `exec` and `cp` answer, and every client then receives all bytes and exit code 0. 64 paused clients are served and the 65th is refused. `rm -f` with 31 paused clients takes 1.1 s; they end with `invalid attachment response`, as before the change
- [x] 2.6 `head -c 500000000 /dev/zero`, five runs: 2.53 to 2.95 s before, 2.51 to 2.54 s after
- [x] 2.7 Host resident memory: 92 MiB with 31 paused clients of 100,000,000 bytes, 85 MiB with 64 of 2,981,888 bytes
- [x] 2.8 Standard input, not fixed: with `head -c 20000000 /dev/zero | nestlet exec -i a sleep 30`, one such process leaves the machine usable, and 2, 8 or 31 make a new `exec` fail after 15 s. The guest agent is the receiver (hyper `proto/h2/server.rs:36-37`: 1 MiB per connection and per stream)
- [ ] 2.9 macOS and Windows hosts, not tested
