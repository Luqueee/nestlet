# Tasks

## 1. Investigate and decide before implementation

- [x] 1.1 Complete the partial reproducible offline evaluation of `oci-client`, `skopeo`/`umoci`, an existing daemonless OCI runtime, and Rust extraction/layer libraries against local OCI layout reading, digest verification, ordered layers, whiteouts, links, limits and failure handling; record versions, prerequisites, licensing/advisory uncertainty and actual results rather than assuming capabilities. Establish whether any prevalidation covers exactly the consumed input with equivalent extraction semantics, including mutation and parser differences.
- [x] 1.2 Extend the controlled guest attachment and execution prototypes without treating the OCI image as a boot disk; evaluate staged ext4 base and independent overlays, identity, cwd, environment, proc/dev, resolver, networking, teardown and privilege requirements. Test known context failures, uncertain start, helper versus workload acknowledgement and process stop beyond the observed cooperative child; record reproducibility and remaining gaps.
- [x] 1.3 Decide materializer, cache representation and atomic no-replace publication, guest adaptation and protocol compatibility/version negotiation based on evidence; document trust boundaries, configurable limits and their defaults, ownership, active-cache lifetime, deferred automatic eviction and corrupted-cache handling. Stop for human approval before implementation if contracts, security model or unapproved privileges/trust boundaries change; stop if no viable approach meets the requirements.

## 2. Local fixture and materialization

- [x] 2.1 Create a reproducible offline self-contained two-layer Linux/amd64 OCI layout with a whiteout, preserved lower file, runnable workload and observable ENTRYPOINT/CMD sentinel; document local paths, provenance, source artifacts, pinned tools and hashes for it and the controlled guest/agent snapshot without requiring a remote origin.
- [x] 2.2 Implement local layout selection and descriptor/content verification, with actionable errors for missing blobs, digest/size mismatch, malformed data, unsupported media and incompatible or ambiguous platforms; never contact a registry.
- [x] 2.3 Implement bounded safe layer materialization in private staging, including whiteout and opaque-directory semantics, containment of traversal and link chains, rejection of dangerous/unsupported entries and consumer-programmable compressed, expanded, per-file and entry-count limits with documented defaults and per-request counters.
- [x] 2.4 Add deterministic tests for correct layered results and opaque directories, mismatched digest, missing/malformed inputs, incompatible platforms, escaping paths and links, dangerous entries and every default and configured resource limit; assert failures leave no outside writes or published partial result.

- [x] 2.5 Support omitted descriptor platforms from verified config, confined guest-absolute symlinks and sticky directories; test selection, budgets, containment and permissions, then retry local images.

- [x] 2.6 Apply the approved directory and regular-file permission policy, enforce nosuid/nodev on the workspace mount, verify regressions and retry local images.

## 3. Cache and workspace lifecycle

- [x] 3.1 Implement immutable verified cache keyed by selected manifest digest, platform and transformation version including `modes-v2`, with unique staging, read-only validation and atomic no-replace publication; concurrent losers use a verified winner or report failure without overwriting it.
- [x] 3.2 Implement independent per-instance writable resources and attachment to the separately controlled guest; preserve source layout and cache, track resource ownership, preserve primary and cleanup errors, and support bounded cleanup/retry consistent with existing lifecycle.
- [x] 3.3 Test concurrent same-key publication, corrupted and preexisting entries without overwrite, cache reuse, separate instance writes, partial failures and cleanup ownership, including a running instance surviving another's stop.
- [x] 3.4 Seal cached disks with fs-verity where available, falling back to a key-bound whole-disk hash, and verify either form on every lookup.
- [x] 3.5 Let `stop` return as soon as the group leader has exited and no other group member remains, instead of waiting for the one-second kill grace.

## 4. Explicit guest execution

- [x] 4.1 Implement the approved agent/runtime and, if required, versioned protocol adaptation to select the instance filesystem and explicit user while preserving existing negotiation, process lifecycle, bounded log delivery and uncertain-outcome semantics.
- [x] 4.2 Test explicit argv, image Env/WorkingDir/User defaults and caller override precedence, known invalid-context failures, confirmed and uncertain workload starts, stdout/stderr, process stop and termination; distinguish helper acknowledgement from workload start and service availability. Demonstrate that workspace creation and startup never run image ENTRYPOINT/CMD and distinguish the deferred service mode from arbitrary process execution.
- [x] 4.3 Integrate opt-in existing networking for the selected guest arrangement without claiming network or application readiness; test local forwarding and outbound access and cleanup, including failed setup.
- [x] 4.4 Implement and test the approved one-time private DNS fallback before Nestlet process starts: network-enabled resolver propagation and capability negotiation, preserve existing entries including dangling symlinks, confined `/etc` resolution and complete no-replace creation, network-disabled behavior, initialization failure, later workload removal and exported-overlay semantics. Verify actual offline resolution and private-instance isolation with real guests under the trusted-guest condition.

- [x] 4.5 Enable loopback and provide private minimal devices and restricted procfs for workspace processes; verify offline behavior, invalid mountpoints, cleanup and real service compatibility.

## 5. Real offline evidence and scope

- [x] 5.1 Add an opt-in real-QEMU test consuming documented local fixture and guest snapshot paths; fail on missing prerequisites and exercise two simultaneous workspaces sharing cache, explicit command env/cwd/user, streamed logs, guest API and outbound network, whiteout, writable isolation, cache reuse and confirmed instance/listener cleanup without internet.
- [x] 5.2 Cover invalid digests, malformed input, incompatible platform, unsafe paths/links, resource limits and concurrent publication with deterministic tests; include relevant real-path failure/cleanup checks where applicable.
- [x] 5.3 Run the focused tests and opt-in real guest verification when implementing, plus the repository's required verification; record actual host, fixture provenance, commands, results, failures and remaining limitations. Do not equate test counts or readiness with security approval, platform support, service readiness or registry support.
