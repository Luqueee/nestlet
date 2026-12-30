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
- [x] 2.8 Standard input before section 3: with `head -c 20000000 /dev/zero | nestlet exec -i a sleep 30`, one such process leaves the machine usable, and 2, 8 or 31 make a new `exec` fail after 15 s. The guest agent is the receiver (hyper `proto/h2/server.rs:36-37`: 1 MiB per connection and per stream)
- [ ] 2.9 macOS and Windows hosts, and the SDKs against a real host, not tested

## 3. Standard input

- [x] 3.1 Set the connection window of the agent's server, and its stream window to 256 KiB
- [x] 3.2 Set the connection window of the host's server
- [x] 3.3 `unread_process_input_does_not_stop_other_operations_and_stays_bounded` (agent) and `unread_input_does_not_stop_other_calls_on_the_same_connection` (host) fail without the connection window (`a process never started`) and pass with it
- [x] 3.4 Rebuild the guest images and pin the two `initramfs.cpio.gz` digests

## 4. Evidence for input (Linux x86-64, QEMU with KVM, guest built from this change, release build)

- [x] 4.1 With 31 processes that do not read 20 MB of input, a new `exec` and `cp` in both directions answer, and `rm -f` takes 31 ms. A process that starts reading after 8 s, beside 30 that never do, receives all 20000000 bytes
- [x] 4.2 31 paused output clients, and 15 blocked inputs with 16 paused outputs: `exec` and `cp` answer and every paused client receives all bytes
- [x] 4.3 Host resident memory: 13 MiB idle, 60 MiB with 31 blocked inputs
- [x] 4.4 Hosts with this change start machines and run `exec` with the released 0.7.13 and 0.7.14 guest images. Two blocked inputs still block such a machine
- [ ] 4.5 aarch64 guest images are built and pinned but not booted
