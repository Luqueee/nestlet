# Design

## Scope and current architecture

The TypeScript `hostConnector` and Go `Connect` currently prefer a shared Unix socket, then launch `nestletd --managed` from `PATH` or a bundled engine. Embedded execution replaces that zero-argument choice, not the CLI or explicitly addressed hosts. The current Rust library exports host, workspace and backend building blocks, but the SDK-facing machine operations and lifecycle are coupled to host/gRPC services; its `state.rs` uses a durable SQLite/WAL store and heavy objects in files. This change must extract or share the service logic, validation and ownership semantics without launching the gRPC server, rather than wrapping the existing daemon in an in-process loopback server.

## Decisions

### Execution and bindings

`Machine.start` and the zero-argument client in each SDK lazily acquire one embedded runtime per client ownership scope. A runtime is a native Rust object in the calling application process, not a daemon, thread-hosted gRPC server, socket client, or separately spawned Nestlet process. Shared Rust application logic implements machine operations, validation, ownership, errors and lifecycle once; the external daemon and embedded entry points both call it. Host-specific authorization and transport checks remain in the external entry point.
 
Expose a narrow, versioned C ABI over that shared logic. Both the TypeScript Node-API addon and Go/cgo adapter call this same ABI; future SDKs can provide their own thin adapters instead of reimplementing runtime behavior. Define ABI version discovery and reject incompatible native libraries before invoking operations; specify opaque handle lifetimes, memory and buffer ownership, async completion, cancellation, backpressure, stream errors and shutdown. Never unwind Rust panics across the ABI, retain invalid Go pointers or invoke callbacks after disposal, and never block Node's event loop on VM operations. Avoid unnecessary copies, while honoring foreign-runtime lifetimes. Prototype these decisions against real Node and Go runtimes before committing to a concrete callback/event mechanism; no generic RPC framework or serialization step is required merely to cross the ABI.
 
The canonical protobuf/API description already generates SDK models, converters and error-reason tables. Continue using that source of truth for both native and external transports, adding generation for repetitive binding metadata only where it removes real duplication. Keep operations, builders and language-idiomatic adapters handwritten under the existing `sdk-generation` contract; do not generate or duplicate business logic in each SDK. Evaluate UniFFI with representative async, stream, cancellation and ownership use cases for future languages: its official bindings cover Kotlin, Swift and Python, but it does not automatically solve Node/Go adapters or native artifact packaging. Record the evaluation and retain the common ABI if it does not meet the contract; adding a new SDK or adopting a new generator is not required by this change.

QEMU and required networking or disk helpers remain child processes; each is owned by a runtime/machine. Start and cleanup are transactional: return a handle only once ownership is established, and report unconfirmed cleanup rather than claiming success. Linux parent-death handling and descriptor ownership must cover races between spawn and parent death and helper descendants, including SIGKILL; no persistent watchdog or external daemon. Prove the lifecycle on the supported kernel and fail initialization if the selected implementation cannot meet the contract.

### UniFFI evaluation

This is a documentation-based evaluation, not a binding or packaging prototype:

- **Async operations:** an operation such as starting a machine can be exposed as an async Rust function. UniFFI maps futures to native asynchronous APIs for its supported languages, with language-specific executor requirements.
- **Streaming and backpressure:** a bidirectional process stream would need an explicitly designed interface, such as async `send` and `next` methods on an object. The documentation reviewed does not establish a native stream mapping or bounded backpressure for this use case; these semantics would need implementation and testing.
- **Cancellation:** UniFFI documents no built-in cancellation of Rust futures. A cancel method and its relationship with in-flight operations, callbacks and close would remain library responsibilities.
- **Ownership:** interface objects use Rust `Arc` references behind foreign proxies. Reference counting alone does not establish Nestlet's deterministic machine shutdown or prevent Rust/foreign reference cycles; explicit close and lifetime tests remain necessary.
- **Languages and distribution:** official full support covers Kotlin, Swift and Python, not the existing Node-API and Go/cgo SDKs. UniFFI generates binding source but does not build the foreign application or package QEMU, helpers and guest assets.

Sources: [supported languages](https://mozilla.github.io/uniffi-rs/latest/), [async and cancellation](https://mozilla.github.io/uniffi-rs/latest/futures.html), [objects](https://mozilla.github.io/uniffi-rs/latest/types/interfaces.html), and [binding generation](https://mozilla.github.io/uniffi-rs/latest/tutorial/foreign_language_bindings.html).

Decision: retain the common C ABI for the current SDKs. Revisit UniFFI for a future supported language only after prototyping its streaming, cancellation, ownership and artifact packaging against the same conformance contract.

### Volatile runtime state

Use an in-memory metadata store and anonymous volatile backing for image preparation, disks, snapshots and scratch data. On Linux, memfd/unnamed files and inherited descriptors are the intended mechanism; QEMU and helper integration must be proven for backing chains, images, sockets, firmware and guest preparation rather than assuming ordinary persistent paths work. No silent fallback to disk-backed temp directories, `XDG_*` stores, persistent image caches or Go first-use engine cache. If required volatile resources cannot be obtained, fail with a useful error before durable side effects. Memory and storage limits, capacity exhaustion, open-FD lifetime and concurrency must be explicit and tested.

A successful close or disposal stops and reaps owned processes and releases all ephemeral objects. Abrupt process termination must not leave application-owned QEMU/helper processes or named runtime files; tests must cover startup and steady-state death. This is a resource-lifecycle requirement, not a secure-erasure claim: OS swap, core dumps, system/network logs and files explicitly chosen by the user are outside Nestlet's ability to guarantee zero traces. Exceeding memory limits fails visibly; no zero-valued or fake result.

Persist data only through explicit user-selected destinations and existing volume/export semantics. Operations that inherently outlive the owning runtime, such as a detached machine, must fail with an actionable error in ephemeral embedded mode rather than silently persisting or deleting a supposedly durable object. Volumes, snapshots, images and restart remain usable in the owning scope; intentionally exported or mounted user data is never deleted during cleanup. External-host behavior remains unchanged.

For embedded system machines, each SDK exposes an explicit import taking a path, generation ID and role and returning the existing system-disk model. The SDK opens the selected source read-only and passes its descriptor through the common ABI; the runtime owns a duplicate while copying and validating it in volatile storage. Only standalone QCOW2 images without external backing files are accepted; the image must contain a bootable system compatible with the Nestlet guest agent. Import leaves the source untouched and publishes no partial generation on validation, cancellation or capacity failure. The resulting disk, its machines and snapshots belong to that runtime and disappear on close. A client explicitly connected to an external host rejects this local-only operation without modifying the host.

### Host selection and compatibility

The default SDK uses the SDK's own matched runtime even if an older system daemon or PATH executable exists. No silent fallback to an external daemon when a binding, platform or resource is unavailable. Explicit existing socket configuration remains supported, including `NESTLET_SOCKET` where the SDK already supports it and Go `Dial`/`DialTCP`; preserve existing transport trust and authentication limitations and do not claim new remote security. Embedded clients do not share runtime state with another process or the system host. Multiple clients and machines have explicit ownership and cannot release one another's resources.

This changes default selection and therefore is a breaking SDK behavior change. Remote and daemon-backed operation, protocol, CLI, persisted host stores and systemd services are not removed. Preserve supported SDK operations and their validation, errors, streams and capability semantics; where an operation cannot satisfy an ephemeral lifetime, return the explicit error above, not a fake success. No auto-upgrade or manipulation of a system host.

### Distribution

Publish the common C ABI implementation, the thin Node-API addon, a C-compatible Rust static library for Go, and matching executable/tool, firmware and guest assets as version-locked SDK installation artifacts. Each language needs its own packaging and platform verification even when bindings are generated. Node packages resolve their bundled files offline. Go must link its native library at build time and include version-matched assets in the application artifact (for example via generated `go:embed`); no manual host install and no first-use asset download or persistent Nestlet cache. This is a packaging design to be validated against Go module size, cgo, cross-compilation, supported toolchains and QEMU's execution needs before release; do not silently fall back to a host. Installation and normal package-manager/build caches are not runtime machine state and may remain on disk.

Only Linux x86-64 with usable `/dev/kvm` is in scope. Package integrity and release provenance follow existing CI controls; preserve required notices and source distribution for third-party tools without asserting an unreviewed license or security guarantee. Embedded artifacts must agree on their version, architecture and asset digests. OCI pulls still use the network when requested; offline execution needs an explicit available image source and does not imply a persistent image cache.

### Verification and migration

Run the same applicable data-driven SDK scenarios against the existing fake/real external hosts and the embedded runtime in both languages; extend reports to distinguish modes and expose skips. Add native-ABI lifecycle, cancellation, missing/corrupt assets, memory exhaustion, isolation, normal and abnormal cleanup and old-system-daemon tests. Run a real KVM VM in each SDK with no daemon, no installed tools or host assets, and writable disk locations instrumented to detect unintended state; report untested platforms and nonrepresentative fake-only results.

Update SDK docs, examples, compatibility guidance, packaging and CI. The existing `sdk-bundled-engine` requirements for daemon priority, `nestletd` inside the engine, optional npm host package and Go first-use persistent cache conflict with this design and are replaced by the corresponding delta requirements. Version the default-resolution change as incompatible under the repository's 0.x SDK policy.
