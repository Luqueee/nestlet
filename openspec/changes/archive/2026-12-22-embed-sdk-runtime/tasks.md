# Tasks

## 1. Embedded runtime and lifecycle

- [x] 1.1 Extract or share the existing host machine-operation logic and validation behind an in-process runtime interface without a daemon, gRPC loopback or SDK socket; retain the external server path and SDK behavior.
- [x] 1.2 Implement per-runtime ownership for concurrent clients, machines and resources, including complete success, failure, cancellation and repeated-close semantics.
- [x] 1.3 Implement and test kernel-backed child ownership for QEMU and all helpers, including spawn races, failed startup, ordinary close, SIGKILL and process reaping without a persistent watchdog.
- [x] 1.4 Enforce supported Linux x86-64/KVM prerequisites with actionable errors and no external-host fallback.

## 2. Ephemeral storage and explicit data

- [x] 2.1 Provide volatile metadata and anonymous backing for image pulls/preparation, disks, overlays, snapshots, guest assets and runtime scratch; prohibit persistent cache and disk-temp fallback.
- [x] 2.2 Adapt QEMU, image and helper interfaces to access volatile descriptors while retaining their required backing chains and lifecycle; enforce bounded resource use and report capacity errors.
- [x] 2.3 Preserve existing in-lifetime image, machine, restart, snapshot and volume semantics; reject detached machines in ephemeral mode and retain explicitly user-selected mounted/exported data.
- [x] 2.4 Test cleanup and isolation across successful execution, resource exhaustion, partial failures, concurrent runtimes and abrupt termination, and verify no named or persistent runtime files remain.
- [x] 2.5 Import standalone caller-selected QCOW2 system disks by descriptor, ID and role into volatile storage, validating before publication and preserving the source across success, failure and cancellation.

## 3. Native bindings and SDK integration

- [x] 3.1 Define and implement one versioned C ABI for Rust runtime operations, handles, buffer ownership, async completion, cancellation, stream backpressure, errors and shutdown; reject incompatible ABI versions and prevent unwinding across the boundary.
- [x] 3.2 Implement thin Node-API and Go/cgo adapters against that same ABI for all applicable operations, with safe foreign-memory ownership, callbacks and cancellation; keep Node's event loop responsive.
- [x] 3.3 Change TypeScript zero-argument clients and facade to the embedded runtime; preserve explicit external socket/environment selection and do not silently fall back.
- [x] 3.4 Change Go `Connect` to the embedded runtime; preserve explicit `Dial`/`DialTCP` and their existing security semantics without fallback.
- [x] 3.5 Test both bindings for error parity, byte streams and backpressure, concurrent close/cancel, foreign-memory lifetime, incompatible ABI versions, multiple clients and absent/old system daemon behavior.
- [x] 3.6 Reuse the canonical API description and existing model, converter and error-reason generation across native and external SDK paths; add only justified reproducible binding generation while keeping language-idiomatic operations and builders handwritten.
- [x] 3.7 Evaluate UniFFI for future SDKs with representative asynchronous, streaming, cancellation and ownership requirements; record support and packaging limitations without making a new language or adoption a prerequisite.
- [x] 3.8 Expose the local-only system-disk import through the versioned ABI and idiomatic TypeScript and Go clients, preserving descriptor ownership and rejecting explicitly selected external hosts.

## 4. Packaging and release

- [x] 4.1 Build version-matched Linux x86-64 Node-API and C-compatible native libraries together with QEMU, required helpers, firmware and guest assets; validate supported toolchains and preserve third-party notices and source distribution.
- [x] 4.2 Package and resolve TypeScript artifacts at installation and Go runtime artifacts at application build without manual installation, first-use engine download or persistent runtime cache.
- [x] 4.3 Verify artifact integrity, version and architecture before execution; test missing, corrupt and mismatched artifacts without external-host fallback.
- [x] 4.4 Update SDK release preparation, CI packaging, provenance, compatible SDK versioning and offline package verification; retain the separate standalone host release.

## 5. Conformance, documentation and integration

- [x] 5.1 Extend language-neutral SDK conformance and reports to distinguish embedded and external fake/real modes; run every applicable scenario for both SDKs, comparing common results and errors and recording real skips and errors.
- [x] 5.2 Run isolated real-KVM tests for both SDKs with no daemon, installed host tools or guest assets, including execution, networking where applicable, exceptional disposal, process death and no persistent runtime state.
- [x] 5.3 Update SDK documentation, examples and migration guidance for embedded defaults, explicit external hosts, package/build size, platform prerequisites, persistence opt-in and swap/core-dump limitations; document the shared ABI, generation, packaging and conformance steps for adding a language.
- [x] 5.4 Validate OpenSpec, focused runtime/binding/SDK tests, release packaging and applicable repository checks; document tested and untested configurations.
  - Verified: Linux x86-64 with KVM, TypeScript and Go, glibc 2.28 native builds, local engine packaging and offline SDK consumers. Not verified: other platforms, a CI-published engine or its signed release provenance.
- [x] 5.5 Exercise system-disk import, source independence, failure and cancellation, and real-KVM snapshot and fork in both SDKs; cover the new contract in shared conformance.
