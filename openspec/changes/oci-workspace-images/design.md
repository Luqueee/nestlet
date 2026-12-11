# Design

## Context

See the proposal for motivation. The current runtime creates an owned qcow2 overlay backed by a caller-provided boot image, launches QEMU, waits for guest readiness and explicitly negotiates control. The agent's versioned protocol exposes Negotiate, Start and Stop; Start currently carries argv, cwd, env and output mode, not a rootfs or user. The agent launches processes in its own guest environment, clears inherited environment and streams bounded output. Networking is opt-in and its forwarding is not application readiness. Existing lifecycle cleanup is bounded, has retry reporting and assumes exclusive instance directories; its identity check and removal are not atomic.

## Goals / Non-Goals

**Goals:** Integrate a local OCI filesystem into this lifecycle while preserving explicit control, per-instance ownership and offline reproducibility; make unresolved integration and security decisions visible before coding.

**Non-Goals:** A bootable OCI image, automatic OCI command execution, a container runtime service, OCI registry or private authentication support, Docker/Compose or host Docker socket, stable SDK, multi-OS support, crash recovery guarantee or approved isolation/security boundary. Future service mode would deliberately apply OCI ENTRYPOINT/CMD and configuration or an explicit override; that is distinct from an arbitrary workspace process and is not specified as implemented here.

## Decisions

### Prepare independently from boot

Input is a path to a complete local OCI layout. Select an unambiguous guest `linux/amd64` manifest, validate index/manifest/config and descriptor sizes/digests, then validate each layer before it can affect a reusable result. Apply layers in order with whiteouts and opaque directories, in owned private staging. The output is a read-only materialized filesystem or compatible image plus verified metadata, not an operating-system boot disk. The guest kernel, boot image and agent remain controlled independently. No internet, registry tag resolution or credentials are required or claimed.

The immutable cache key includes selected manifest digest, guest platform and an explicit materializer/format version covering semantics that influence output. Keep any necessary verified OCI configuration alongside the result; do not execute ENTRYPOINT/CMD. Input blobs may be temporary or cached only as a separate verified implementation choice; the shared contract is the complete verified materialization and its metadata. Never mutate the caller's layout. A unique staging directory per attempt and a no-replace atomic publication within the same filesystem prevent partial readers or overwriting another published result. A concurrent loser verifies/uses the winner or fails truthfully, then removes only its staging. Validate existing entries without writing into them; define corruption handling and cache ownership before implementation, with no silent replacement or deletion. Cache eviction is separate from instance cleanup, and cannot remove a base used by a live instance. Process crashes and orphan recovery are not promised.

Each workspace uses its own writable overlay and owned temporary resources over the immutable result; the existing boot overlay is a separate resource. Decide after a small prototype how the prepared filesystem is attached and made available to the controlled guest, including cache-backed resource lifetime, mount ownership, teardown ordering and failure/retry reporting. Do not assume the current qcow2 boot overlay can directly represent an OCI rootfs. Instance stop and partial-start cleanup must preserve the layout, cache and other instances and preserve primary plus cleanup failures.

### Guest execution and integration gate

A caller's explicit command must run with its requested argv in the workspace filesystem, with image Env, WorkingDir and User as defaults and caller overrides taking precedence. The agent remains outside the filesystem and manages the process, logs, stop and uncertain outcomes using the existing control lifecycle. Start currently cannot express filesystem selection or user identity: investigate the smallest viable guest-side adaptation, including how the filesystem reaches the agent and how uid/gid, supplementary groups, cwd, executable lookup and environment are established. Establish exact behavior for unsupported users and context failures. If protocol changes are necessary, define negotiation/version compatibility and handling of existing clients before implementation; do not silently repurpose current Start. No public API shape is decided here.

Mount layout, proc/dev, resolver availability, network reachability and teardown depend on the selected guest integration and are not proven. Investigate how to supply only the necessary facilities without modifying shared image content, verify behavior under the existing opt-in network model, and document the residual exposure. A chroot alone is not a security boundary. Do not claim that mounting, resolver setup, user isolation or VM security has been validated by this plan.

### Untrusted input and technology evaluation

Before implementation, evaluate with a small local reproducible experiment: `oci-client` for layout/manifest/blob capabilities (do not assume it applies layers); `skopeo`/`umoci` for local import, unpacking, whiteouts and host prerequisites; an existing OCI runtime for actual suitability without requiring a daemon; and Rust archive/extraction libraries for OCI layering, path/link safety and resource limits. Record versions, license/advisory status as actually known, subprocess/privilege and deployment costs, platform behavior, offline operation, concurrency and failure semantics. Select the least complex approach that demonstrably meets the requirements, or stop if none does; no crate, driver interface or tool is preselected. Use Rust for project implementation and fixtures, not Python, and no host Docker socket.

Define and test explicit compressed, decompressed, entry-count and individual-file limits before processing; enforce containment for traversal, absolute paths, symlink/hard-link chains and special files, and reject unsupported features rather than escaping staging. Whiteout handling must not follow attacker-controlled links. These measures reduce concrete risks but do not constitute a security approval. Stop for human approval before implementation if the chosen adaptation changes an existing contract, alters the security model or requires an unapproved trust/privilege boundary; policy metadata and local tests are not approval.

### Evidence and fixtures

Build or provide a local OCI layout with two layers: a lower file removed by an upper whiteout, preserved lower content, a runnable guest workload and OCI command metadata that would make accidental automatic execution observable. Document deterministic recipe, tool versions, source/provenance and hashes, including locally supplied source artifacts by path; likewise document controlled guest snapshot and agent provenance and path. Do not require a remote origin or claim reproducibility from a hash alone. The real opt-in run uses owned local endpoints and bounded timeouts: boot two guests sharing the verified cache, explicitly start a process with env/cwd/user, observe binary-safe stdout/stderr and outcome, exercise a guest API through forwarding and guest outbound access, modify one workspace and establish isolation, stop each, and confirm listener and instance cleanup with cache and inputs retained. No test count is evidence of behavior.

## Initial investigation (Linux x86-64)

The [OCI tool comparison](evidence/tool-evaluation.md) and [guest attachment spike](evidence/guest-spike.md) record the commands, local inputs, results and limitations. The evaluation found that umoci materialized the tested layers and runc executed an explicit process in a separate local rootless bundle; neither result verifies Nestlet integration or the requirements for untrusted input. Skopeo's local copy and umoci's unpack have different responsibilities. Platform selection, resource limits, cleanup and security remain Nestlet decisions rather than established helper guarantees.

The guest spike mounted a separate ext4 disk and ran an explicit process there with numeric identity, working directory and environment. It did not use the Nestlet agent or protocol, verify DNS resolution or demonstrate safe device exposure, shared caching or production teardown. These results do not establish a security boundary or other host-platform support.

A [follow-up investigation](evidence/materialization-limits.md) tested benign numeric boundaries using instrumented `tar` and `flate2` streams. It did not demonstrate OCI materialization or the full limits policy. Existing OCI-oriented Rust libraries and umoci require further evaluation; none has been selected. In particular, a separate prevalidation pass must use the exact same input and parsing semantics as extraction, rather than assuming a mutable path is stable.

A [real-agent attachment experiment](evidence/real-agent-attachment.md) ran an executable by its mounted path through the existing v1 agent, observed separate binary stdout and stderr, stopped a process and cleaned up the runtime-owned VM resources. The guest root and uid remained unchanged; the extra disk was supplied by a test wrapper and was not owned by the runtime. DNS and disk teardown remain untested.

Tasks 1.1 and 1.2 remain open: the complete limits and link-handling evaluation and the integration and teardown evidence are not established. No materializer, cache representation, protocol change or trust boundary is approved by these experiments.

## Risks / Trade-offs

- Untrusted layer extraction and guest execution introduce unresolved host and guest attack surfaces; validation tests are not a security review or a VM isolation guarantee.
- Filesystem attachment, identity mapping, `proc`, `dev` and DNS may need privileges or protocol changes; choose and review them before implementation rather than pretending an established mechanism exists.
- Cache atomicity depends on filesystem and operating-system primitives; durability, stale staging and active-reader eviction require explicit treatment, without claiming crash recovery.
- External helpers increase reproducibility and lifecycle costs; pure Rust alternatives may lack required OCI semantics. A local experiment must decide rather than treating a package name as evidence.
- Existing process start timeouts can leave outcomes uncertain, and cleanup can be unconfirmed; preserve these distinctions in the new integration. Real tests establish only the documented host and fixture scope.
