# Tasks

## 1. Investigate and decide before implementation

- [ ] 1.1 Run a reproducible offline evaluation of `oci-client`, `skopeo`/`umoci`, an existing daemonless OCI runtime, and Rust extraction/layer libraries against local OCI layout reading, digest verification, ordered layers, whiteouts, links, limits and failure handling; record versions, prerequisites, licensing/advisory uncertainty and actual results rather than assuming capabilities.
- [ ] 1.2 Prototype controlled guest filesystem attachment and explicit execution without treating the OCI image as a boot disk; establish workable identity, cwd, environment, proc/dev, resolver, networking, teardown and privilege requirements, recording what remains unverified.
- [ ] 1.3 Decide materializer, cache representation and atomic no-replace publication, guest adaptation and protocol compatibility/version negotiation based on evidence; document trust boundaries, limits, ownership, active-cache lifetime and corrupted-cache handling. Stop for human approval before implementation if contracts, security model or unapproved privileges/trust boundaries change; stop if no viable approach meets the requirements.

## 2. Local fixture and materialization

- [ ] 2.1 Create a reproducible offline self-contained two-layer Linux/amd64 OCI layout with a whiteout, preserved lower file, runnable workload and observable ENTRYPOINT/CMD sentinel; document local paths, provenance, source artifacts, pinned tools and hashes for it and the controlled guest/agent snapshot without requiring a remote origin.
- [ ] 2.2 Implement local layout selection and descriptor/content verification, with actionable errors for missing blobs, digest/size mismatch, malformed data, unsupported media and incompatible or ambiguous platforms; never contact a registry.
- [ ] 2.3 Implement bounded safe layer materialization in private staging, including whiteout and opaque-directory semantics, containment of traversal and link chains, rejection of dangerous/unsupported entries and explicit compressed, expanded, per-file and entry-count limits.
- [ ] 2.4 Add deterministic tests for correct layered results and opaque directories, mismatched digest, missing/malformed inputs, incompatible platforms, escaping paths and links, dangerous entries and every resource limit; assert failures leave no outside writes or published partial result.

## 3. Cache and workspace lifecycle

- [ ] 3.1 Implement immutable verified cache keyed by selected manifest digest, platform and transformation version, with unique staging, read-only validation and atomic no-replace publication; concurrent losers use a verified winner or report failure without overwriting it.
- [ ] 3.2 Implement independent per-instance writable resources and attachment to the separately controlled guest; preserve source layout and cache, track resource ownership, preserve primary and cleanup errors, and support bounded cleanup/retry consistent with existing lifecycle.
- [ ] 3.3 Test concurrent same-key publication, corrupted and preexisting entries without overwrite, cache reuse, separate instance writes, partial failures and cleanup ownership, including a running instance surviving another's stop.

## 4. Explicit guest execution

- [ ] 4.1 Implement the approved agent/runtime and, if required, versioned protocol adaptation to select the instance filesystem and explicit user while preserving existing negotiation, process lifecycle, bounded log delivery and uncertain-outcome semantics.
- [ ] 4.2 Test explicit argv, image Env/WorkingDir/User defaults and caller override precedence, failure for invalid context, stdout/stderr and termination; demonstrate that workspace creation and startup never run image ENTRYPOINT/CMD and distinguish the deferred service mode from arbitrary process execution.
- [ ] 4.3 Integrate opt-in existing networking for the selected guest arrangement without claiming network or application readiness; test local forwarding and outbound access and cleanup, including failed setup.

## 5. Real offline evidence and scope

- [ ] 5.1 Add an opt-in real-QEMU test consuming documented local fixture and guest snapshot paths; fail on missing prerequisites and exercise two simultaneous workspaces sharing cache, explicit command env/cwd/user, streamed logs, guest API and outbound network, whiteout, writable isolation, cache reuse and confirmed instance/listener cleanup without internet.
- [ ] 5.2 Cover invalid digests, malformed input, incompatible platform, unsafe paths/links, resource limits and concurrent publication with deterministic tests; include relevant real-path failure/cleanup checks where applicable.
- [ ] 5.3 Run the focused tests and opt-in real guest verification when implementing, plus the repository's required verification; record actual host, fixture provenance, commands, results, failures and remaining limitations. Do not equate test counts or readiness with security approval, platform support, service readiness or registry support.
