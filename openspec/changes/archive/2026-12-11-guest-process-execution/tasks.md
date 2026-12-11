# Tasks

## 1. Transport evidence and boundary review

- [x] 1.1 Extend the preliminary Go proof with an isolated Rust client and server over the real host Unix socket and guest virtio-serial device, exchanging a gRPC unary request and binary streaming; record fixture provenance, dependency and tool versions, exact commands, outputs and failures. Do not modify the runtime or signal unrelated host processes.
- [x] 1.2 Exercise the protocol transition after readiness and a controlled disconnect or guest exit. Identify whether the selected gRPC implementation supports the required byte stream, deadlines and bounded streaming; record any unverified flow-control or concurrency behavior without claiming it passed.
- [x] 1.3 Present the transport evidence, proposed process-ownership and descendant-stop semantics, abandoned-consumer behavior, guest/protocol file layout and dependency choices for human review. Obtain explicit approval of any new workspace boundary, dependency or policy change before implementing it; stop and revisit the design if the transport gate fails.

## 2. Versioned control and guest fixture

- [x] 2.1 After phase 1 review, implement the smallest approved internal guest-agent and versioned protocol boundary, with reproducible generated artifacts and required architecture registration; do not introduce a generic driver or stable public SDK.
- [x] 2.2 Preserve lifecycle-only readiness and implement a bounded, explicit transition to versioned guest control; test mismatched, readiness-only and disconnected guests without weakening existing lifecycle tests. Do not claim that process execution is available before phase 3 implements it.
- [x] 2.3 Build a controlled guest fixture for the versioned control channel from documented, pinned inputs; keep guest tools and test assets outside production source directories and do not fetch mutable assets during tests. It must not pretend to execute processes.
- [x] 2.4 Run focused protocol and fixture checks plus the repository's applicable local verification; record results and stop for review before the next phase.

## 3. Guest process lifecycle and output

- [x] 3.1 Implement owned process start with explicit executable, argument vector, working directory and environment, distinguishing acknowledgement, startup failure, exit status and signal termination. Extend the controlled fixture to use the real production agent and exercise actual process execution.
- [x] 3.2 Implement independently correlated concurrent executions and bounded stop using the reviewed ownership and descendant scope; never signal unrelated host processes or other independently started guest processes.
- [x] 3.3 Implement byte-preserving stdout and stderr streaming with bounded buffers, backpressure or explicit output failure, an explicit abandoned-consumer policy and a bounded inherited-pipe drain. Service output inherits host stdout and stderr by default, may be explicitly ignored, or may use callbacks established before start. Any output-collecting convenience has a finite limit and reports overflow.
- [x] 3.4 Add deterministic tests for default host forwarding, explicit ignore, callbacks receiving immediate initial output, binary and split UTF-8 output, independent concurrent commands, invalid executable or directory, slow and abandoned consumers, output bounds, inherited pipes, signal termination, stop, disconnect and uncertain outcomes; verify the affected tests and stop for review.

## 4. Real guest verification and documentation

- [x] 4.1 Run an opt-in real-QEMU/KVM smoke using a controlled guest: execute a short command and a long-lived process, observe both output streams and stop only the owned guest process and VM; verify failures and cleanup.
- [x] 4.2 Run the documented repository verification and applicable focused tests; record exact commands, versions, fixture inputs, host, results and missing prerequisites, and explicitly separate real integration from deterministic test doubles.
- [x] 4.3 Document internal usage, output and termination semantics, cancellation, limits and unverified platforms without claiming isolation, application readiness, human integration approval or a stable public API; request review before synchronization and archival.
