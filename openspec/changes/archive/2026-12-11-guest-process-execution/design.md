# Design

## Context

`nestlet-runtime` launches QEMU, waits for `NESTLET_READY_V1\n` over a private Unix socket backed by virtio-serial, and retains the connection. The current controlled guest fixture sends only that message and does not execute processes. The independent spike demonstrates a line-oriented control channel and concurrent process output but loses non-UTF-8 bytes and lacks bounded streaming and per-process cancellation; it is not production code or a security boundary.

## Goals / Non-Goals

**Goals:** Define a general process capability for commands and services with observable failures, byte-preserving output, bounded resource use and an owned lifecycle. Keep the existing workspace lifecycle semantics and isolate workload policy from VM mechanics.

**Non-Goals:** A stable SDK or external wire-compatibility guarantee, a generic QEMU driver, OCI images or containers, Docker management, networking, guest-escape protection, cross-platform support or crash recovery.

## Decisions

### Boundaries and responsibilities

The host runtime owns the VM, control connection and mapping from requests to process handles. A Rust guest agent owns guest process creation, output collection, termination and reaping. Nestlet reports raw process state and output; consumers such as Luqu decide what constitutes an application, service readiness, log presentation or test result. Docker, if added later, is a guest workload rather than a host Docker socket or a special case in the process protocol.

A small versioned Protocol Buffers contract and gRPC are the preferred direction agreed for host-agent communication. The user approved `nestlet-agent` as an internal guest executable and `nestlet-protocol` as the single owner of the versioned schema and generated bindings, with directed runtime-to-protocol and agent-to-protocol dependencies registered in the architecture policy. Approved dependency candidates are Tokio, tonic, prost, tonic-build, protoc, hyper-util, tower, tokio-stream and libc or a suitable typed Unix alternative; use only what is needed and verify selected versions and reproducible generation. Generated code is not hand-edited. These boundaries do not approve a stable public API or a generic driver for a hypothetical second VM backend.

### Channel transition and readiness

A new controlled guest agent locates and opens the guest control device for reading and writing. It sends the existing readiness bytes only once it can accept the host's protocol transition and sends no other bytes until the host requests that transition. The host consumes the full readiness message before switching to the negotiated versioned protocol on the same connection. This avoids coalescing readiness with HTTP/2 bytes, which the current readiness parser would reject. The existing readiness-only fixture and lifecycle smoke remain supported; a separate guest fixture exercises process operations. Readiness alone does not promise process support: requesting that capability against a readiness-only or mismatched guest fails explicitly within a bounded deadline.

First prove that a Rust gRPC client and server can exchange a unary request and binary streaming over the real host Unix socket, QEMU virtio-serial and guest device. Check startup, EOF and guest failure handling, and record exact tool and fixture inputs. If adaptation, shutdown or flow-control requirements do not work, stop and return to design review instead of introducing a host TCP proxy or silently replacing gRPC. No network listener or externally reachable endpoint is required for this channel.
 
#### Preliminary real-transport evidence

On Linux x86-64/KVM, an isolated Go 1.25.0 proof used QEMU 11.1.4, gRPC Go 1.79.3 and protobuf Go 1.36.11. A host unary call returned `67756573743a000102ff` and a bidirectional stream echoed 16 chunks of 65,536 bytes with matching SHA-256 `765966ddd99464d2b5a27e3ee73cf9fe686f4ebac5bd9a0fadb766ec4fc70ea2` and client-observed EOF. The guest opened `/dev/vport0p1`; the VM had no network or disk. The experimental command was `timeout 55s /tmp/virtio-grpc-proof.RCpDnwS8/run.sh`; scripts, logs, source and checksums are currently in that temporary directory and are not durable repository inputs. The guest kernel had SHA-256 `08450c2a4dfd0fb752ad917b56d0c49b9a7f5b3ee92a614e5d3b824009cc4cba`.

A second controlled Go run captured a deadlock after the successful exchange: the proof listener waited for a second connection without closing. Its guest agent was PID 1, so its exit produced a kernel panic. This identifies a failure in that experimental listener, not proof of an inherent virtio-serial failure. Its deadline methods were no-ops.
 
A separate Rust-to-Rust proof subsequently used Rust 1.100.1, tonic 0.12.3, protoc 36.2 and a statically linked musl fixture. `timeout 32s /tmp/virtio-grpc-proof.RCpDnwS8/rust/run.sh` exchanged the same unary bytes and 1 MiB stream with the same hashes and EOF, then received a shutdown RPC response. The guest log reported a clean server stop and guest poweroff. This demonstrates that combination over real virtio-serial, not the repository's pinned Rust 1.99.1 or production integration. The experimental `AsyncFd` adapter does not implement write half-close.

The Rust fixture used the following build and archive commands, with a pre-existing musl target and separately provisioned Cargo dependencies:

```sh
cd /tmp/virtio-grpc-proof.RCpDnwS8/rust
export CARGO_HOME="$PWD/cargo-home" CARGO_TARGET_DIR="$PWD/target"
cargo build --target x86_64-unknown-linux-musl --release > build.log 2>&1
cp target/x86_64-unknown-linux-musl/release/virtio-rust-proof root/init
(cd root && find . -print0 | cpio --null -o -H newc 2>/dev/null | gzip -1 > ../initramfs-rust.cpio.gz)
sha256sum root/init initramfs-rust.cpio.gz > SHA256SUMS
```

The binary SHA-256 was `4c4f7042eaa7a14f582018ca288ada73583febbe13e2cafcf2a1511480001907` and the initramfs SHA-256 was `d6ba0a2038bb2217b096307fd62259a5082f9ee0944b412974ce4888b99f4585`. These hashes identify this build; no cross-host reproducibility was established.

#### Readiness transition and guest exit evidence

A separate Rust 1.100.1 / tonic 0.12.3 experiment on Linux x86-64, QEMU 11.1.4 and KVM extended the proof in `/tmp/nestlet-transition.ItmCLjh9`. Running `./run.sh normal` and `./run.sh disconnect` there returned host and owned QEMU exit status zero in both cases. The temporary directory contains the test source, fixture, scripts, checksums and guest and host logs; it is not a durable repository fixture. A separate copy compiled offline with Rust 1.99.1 and the experiment's existing Cargo.lock and dependency cache; this establishes compilation for that host target only, not a Rust 1.99.1 VM run.

In each case the guest sent `NESTLET_READY_V1\n` and waited for `START_GRPC_V1`; the host observed the exact readiness bytes and no additional bytes during a 500 ms interval before sending that request. The normal case then exchanged the unary bytes and the 1 MiB binary stream with matching SHA-256 `765966ddd99464d2b5a27e3ee73cf9fe686f4ebac5bd9a0fadb766ec4fc70ea2`. A 300 ms RPC timeout against a handler sleeping for 3 seconds returned tonic `Cancelled: Timeout expired`, not `DeadlineExceeded`. A separate guest powered itself off during a pending RPC; the host observed `Unknown: transport error` rather than a successful response. This test did not exercise a process exit or verify server-side cancellation.

The fixture's init binary SHA-256 was `fc1d099f4b519b18272d3725275f4d9f3fa0f2e61968cacdf4c8d4fa9f40a765`, its initramfs SHA-256 was `788faaaa1e46a39d2037188044bbe4319865ac07d6e38348293527c76d9671dc`, and its guest kernel matched the earlier checksum. The guest adapter uses a stable owned nonblocking descriptor with `AsyncFd`; its `poll_shutdown` is a no-op, so the gRPC stream EOF does not prove a device half-close. Real-guest operation compiled with Rust 1.99.1, reconnection, abrupt transport severance without guest shutdown, server-side cancellation and bounded memory or fairness under slow consumers remain unverified. These results do not establish production readiness or safety against hostile guests.

### Process and event model

An internal start request carries a nonempty argument vector and explicit working directory and environment; it never invokes a shell implicitly. Start acknowledgement is distinct from process exit and application readiness. Each successful start identifies exactly one owned execution; output events distinguish stdout from stderr and carry bytes, followed by a confirmed exit result only after output is accounted for. A signal termination is distinct from an exit code. A second operation requests termination of that execution without touching another execution or any unrelated host process.

Short commands and long-lived services use the same underlying lifecycle. A convenience collector may exist at the host boundary only if it has an explicit finite limit and returns a limit error rather than silently truncating. Cancellation, output exhaustion and connection loss must be explicit; process outcomes that cannot be confirmed are uncertain, not fabricated. For ordinary descendants, the approved direction is a separate process group per execution inside the guest, with bounded graceful and forced termination. The agent must establish that a group remains owned before signalling it; it must not rely solely on a stale PID or signal host groups or other executions. Descendants that leave the group are outside this guarantee; stronger cgroup-based management is not approved or proven. Cleanup after a lost connection and group identity handling must be documented and tested.
 
### Log consumption
 
The consumer does not need to iterate over protocol events to print or handle logs. A process started in streaming mode inherits host stdout and stderr by default; an explicit ignore mode discards both without delivering them; byte callbacks may instead be configured separately for stdout and stderr. Configure the selected sinks before starting the process so immediate output is not missed. Forwarding or callback failures must be surfaced, not silently treated as complete output. Text decoding, if offered later, must preserve decoder state across chunks.
 
Illustrative TypeScript only; this change defines no stable SDK or approved public signature:
 
```ts
await workspace.spawn({ command: ['node', 'server.js'] }); // inherit by default
 
await workspace.spawn({
  command: ['node', 'server.js'],
  logs: {
    stdout: (data) => logger.info(data),
    stderr: (data) => logger.error(data),
  },
});
 
await workspace.spawn({ command: ['node', 'server.js'], logs: 'ignore' });
 
const result = await workspace.exec({ command: ['node', '--version'] });
```
 
`exec` collects output with a finite limit; it does not implicitly inherit the service's default log mode. The approved abandoned-consumer direction is an explicit observation failure and a request to stop that execution, rather than indefinite blocking. The precise internal Rust interface, partial callback selection and numeric collection limit remain subject to review. No text conversion, extra imports or event-loop consumer are required for ordinary log forwarding.

### Output flow and fairness

Bound frame sizes, per-execution queues and total outstanding work. Preserve bytes in order within each observed stream; stdout and stderr have no total cross-stream order. When a sink is slow, use flow control to backpressure that execution or surface an explicit failure; do not silently drop observed output, spawn unbounded tasks or buffer entire logs. An explicitly ignored stream is discarded by choice without requiring transmission. A stalled execution must not indefinitely prevent unrelated requests or the stop/control path from making progress. Define and test the behavior of an abandoned consumer explicitly. If a descendant retains an output pipe after the main process exits, bound the drain and report incomplete output rather than waiting forever or claiming full delivery.

### Verification and migration

Phase 2 proves the versioned control transition with a real agent and controlled guest fixture without advertising process execution. Phase 3 implements process execution in that production agent and extends the fixture to exercise it; the fixture must not simulate successful execution as a substitute.

On Linux x86-64 with KVM and QEMU 11.1.4, Rust 1.99.1 and protoc 36.2, `CARGO_HOME=/tmp/nestlet-transition.ItmCLjh9/cargo-home NESTLET_CONTROL_SMOKE_FIXTURE=/tmp/nestlet-control-v3.PmWcLXpR/fixture rustup run 1.99.1 cargo test -p nestlet-runtime --test real_qemu --locked --offline real_qemu_guest_control -- --ignored --nocapture` passed against the actual guest agent. The temporary fixture's kernel, initramfs and base image SHA-256 values were respectively `08450c2a4dfd0fb752ad917b56d0c49b9a7f5b3ee92a614e5d3b824009cc4cba`, `1eb77804952f33c51f00533ba6e9018286aa40fd2d00201f4e3e23cb07526b41` and `a868962514df6e6678042c72d4eebca7b842a2e4edd1df7e00bdf626a6fac15c`. The smoke negotiated version 1 and stopped and cleaned only its owned VM; it did not test process execution.

With the pinned tools on PATH and `CARGO_HOME=/tmp/nestlet-transition.ItmCLjh9/cargo-home CARGO_NET_OFFLINE=true`, `bash scripts/test-verify.sh && bash scripts/verify.sh local` passed formatting, compilation, Clippy, 31 Rust tests, dependency bans, OpenSpec validation and the architecture policy check. The verification fixture tests use simulated tools; the ordinary suite ignored the two opt-in VM tests. `cargo-deny` reported duplicate-version warnings. Focused control tests passed for a valid transition, mismatched version, readiness-only timeout, disconnection and callers with and without a Tokio runtime. The earlier offline run lacked platform-specific dependency cache entries; a subsequent online verification retrieved the locked dependencies before the successful offline run.

The fixture instructions now fix a Linux x86-64 build image by digest and the Rust, protoc and cpio archives by SHA-256. The Cargo cache is provisioned separately from `Cargo.lock`; builds run offline with fixed container paths. Two independent builds on this host produced byte-identical agent binaries, generated protobuf bindings and fixture outputs; the agent SHA-256 was `757de0e8a37f77ad2fe1cb6bebd013bf5b643d2d8dc18f3ee4e745c241ad56ce`, bindings `31e78d0769b920d2dc1a26f946916437f58aed28000d55cad9aaccae56967427` and initramfs `6f911fd63b8d8ecd9f4d3f7dc998f02c45ad85243a948b9308a659508bc14de3`. A further run provisioned an empty Cargo cache, built twice offline and compared those outputs successfully. The QEMU/KVM control smoke passed using the reconstructed fixture. The image is third-party and the protoc and cpio hashes were recorded from HTTPS downloads, not verified against independently authenticated publisher signatures; pins establish selected bytes, not authenticity. Other hosts, image availability and musl builds remain unverified.

Phase 3 uses a bounded guest supervisor and per-execution host observers. On this Linux x86-64 host with QEMU/KVM 11.1.4 and Rust 1.99.1, the rebuilt fixture at `target/process-repro-server.R7VXXlIo/a/fixture` had initramfs SHA-256 `135174e9f6ac617395812355dcc5a78c14ff5e7cc26fbb17d61e194c1e546f0d`; its two offline builds matched. `NESTLET_CONTROL_SMOKE_FIXTURE=... CARGO_HOME=/tmp/nestlet-transition.ItmCLjh9/cargo-home rustup run 1.99.1 cargo test -p nestlet-runtime --test real_qemu --locked --offline real_qemu_guest_process_execution -- --ignored --nocapture` passed: actual guest executions preserved binary stdout and stderr, received the requested context, rejected missing executable and directory, and stopped two long-lived processes independently. The opt-in test cleaned up its own VM and checked the base image. With the same Cargo home and `CARGO_NET_OFFLINE=true`, `bash scripts/test-verify.sh && bash scripts/verify.sh local` passed formatting, compilation, Clippy, 45 Rust tests, dependency bans, OpenSpec validation and architecture checks; duplicate dependency versions produced warnings. Host unit tests simulated the protocol server; agent unit tests used owned host children with group signals simulated. Real virtio cancellation before acknowledgement, other host platforms, escaped descendants and complete process-tree disappearance remain unverified. A confirmed stop establishes the leader was reaped and the requested group signals did not fail, not that every descendant has disappeared.

#### Phase 4 verification

On Linux 7.3.8-1-cachyos x86-64, QEMU and qemu-img 11.1.4, rustc 1.99.1, protoc 36.2 and OpenSpec 2.3.0, the following commands ran from the repository root:

```sh
export CARGO_HOME=/tmp/nestlet-transition.ItmCLjh9/cargo-home
export NESTLET_CONTROL_SMOKE_FIXTURE=/data/projects/nestlet/target/process-repro-server.R7VXXlIo/a/fixture
rustup run 1.99.1 cargo test -p nestlet-runtime --test real_qemu --locked --offline real_qemu_guest_process_execution -- --ignored --nocapture
export PATH="/data/projects/luqu-sandbox/node_modules/.bin:$PATH" CARGO_NET_OFFLINE=true
bash scripts/test-verify.sh && bash scripts/verify.sh local
env -u NESTLET_CONTROL_SMOKE_FIXTURE rustup run 1.99.1 cargo test -p nestlet-runtime --test real_qemu --locked --offline real_qemu_guest_process_execution -- --ignored --nocapture
```

The real-guest smoke passed with a short command, binary stdout/stderr, explicit context, invalid executable and directory, two independently stopped long-lived processes and owned VM cleanup. The local verification passed 45 Rust tests, formatting, compilation, Clippy, dependency bans, OpenSpec and architecture checks; duplicate versions produced warnings. The final command failed as expected before starting a VM, identifying the missing fixture variable. Ordinary tests ignore real-VM tests: their fake protocol server and simulated guest group signals do not constitute integration evidence. Panic cleanup paths were not deliberately triggered.

The fixture kernel SHA-256 was `08450c2a4dfd0fb752ad917b56d0c49b9a7f5b3ee92a614e5d3b824009cc4cba`, base image `a868962514df6e6678042c72d4eebca7b842a2e4edd1df7e00bdf626a6fac15c`, initramfs `135174e9f6ac617395812355dcc5a78c14ff5e7cc26fbb17d61e194c1e546f0d`, and `Cargo.lock` `3b6b4e0e70751ca8cfadc4ef445ec205c39bb5602dab5ce7be2ad93c6ac5fa4b`. The process-usage Rust example in the README compiled against the built local runtime. Real virtio cancellation before acknowledgement, other host platforms, escaped descendants and complete process-tree disappearance remain unverified; this is not human review or integration approval.

Keep deterministic protocol and process tests separate from production sources, and exercise real framing, binary data, concurrent requests, startup errors, stop, channel loss, pipe retention and bounded output. Preserve existing workspace lifecycle tests. An opt-in real QEMU/KVM smoke uses an owned disposable guest, starts a command and a long-lived process, observes stdout and stderr, stops only its own process and VM, and checks guest and host cleanup. Report test commands, fixture provenance and exact host; do not present local tests as human review or portability evidence. Build fixture assets from explicit pinned inputs rather than downloading mutable assets during tests.

## Risks / Trade-offs

- HTTP/2/gRPC may impose adapter, buffering or concurrency complexity on a serial byte stream. The real-transport spike is a gate, not evidence of production readiness.
- Backpressure can block the guest process when its caller stops consuming. This is preferable to silent data loss but must be observable and cancellable.
- Stopping a process tree safely across guest process exit, forks and escaped descendants needs an ownership model; do not promise stronger cleanup than the chosen and tested mechanism provides.
- Guest root can interfere with the guest agent and other workloads; neither this design nor the private host socket proves a security boundary.
- The current tested setup is one Linux x86-64/KVM host. Other hosts, accelerator combinations and guests remain unverified.
