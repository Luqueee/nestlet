# Tasks

## 1. Image crate and helper

- [x] 1.1 Move OCI verification, staging, extraction, limits, and their tests to `nestlet-images`. Register the real package and `nestlet-runtime -> nestlet-images` dependency in `architecture-policy.json`; remove redundant runtime dependencies. Verify the moved OCI tests (including layer digest, whiteouts, permissions, and bounded failure) and the workspace inventory with no dependency back to the runtime, VMM, protocol, or agent.
- [x] 1.2 Move `nestlet-oci-prepare` and its helper tests to `nestlet-images`. Migrate the static build command and docs; keep the program name, JSON limits, mount flags, metadata bytes, parser bounds, and unmount error behavior. Verify helper metadata tests and that the documented locked static build produces the guest executable at the expected path.
- [x] 1.3 Migrate runtime, CLI, and test callers to the owning crate, with no legacy OCI re-exports. Keep the metadata-only default-command path distinct from verified layer inputs. Verify CLI default argv, explicit overrides and no implicit image command at preparation/start; prove the metadata-only result cannot publish a prepared disk.
- [x] 1.4 Rewire `guest_oci` to the moved selectors and limits without moving lifecycle or cache ownership. Verify the same cache key and integrity record for identical guest assets, image, limits, and blank disk, a different key for changed initramfs contents, and existing corruption, cleanup, and concurrent no-clobber cases.

## 2. v3 contract and agent boundary

- [x] 2.1 Define the v3 service, platform and capability enums, explicit roots, bounded workspace DNS request, and one event schema. Wire generated clients/servers through `nestlet-protocol` and keep existing readiness/transport tokens. Verify the version, platform, root and feature boundaries with deterministic protocol tests, including malformed/unknown values and unsupported versions.
- [x] 2.2 Move the Linux virtio-serial port adapter and OS-specific guest operations into Linux modules without changing the existing mount, DNS, metadata, credential, procfs, PTY, exec observation, or process supervision semantics. Verify guest transport framing, mount and resolver preservation, process exit observation, and guest statistics isolation with the affected agent tests.
- [x] 2.3 Serve one v3 service on that transport. Route guest-root and workspace-root `Start` explicitly, keep `Run` workspace-root only, perform bounded workspace DNS configuration, and share one process registry and event stream contract with `Stop`. Test both roots, rejection of missing/unsupported roots, unavailable workspace context, workspace-only fields on guest commands, invalid foreground requests, and independent process stops.

## 3. Host cutover and compatibility

- [x] 3.1 Change `control.rs` and lifecycle to one bounded v3 negotiation with platform validation and cached capabilities. Gate optional workspace DNS before execution; retain primary and owned-cleanup failure reporting. Verify one negotiation for repeated requests, v1/v2-only service rejection, wrong or absent platform/version, missing DNS capability, no response, and no workload or usable endpoint for a failed managed acquisition.
- [x] 3.2 Move `process.rs`, `foreground.rs`, host Attach, `guest_oci`, and their tests to the v3 session and explicit roots. Check workspace proxy, foreground and statistics features before their RPC, without retries or fallbacks. Verify binary capture, process and PTY events, stop, exit vs signal, loss of acknowledgement and channel, proxy defaults and overrides, and rejected features issuing no workload RPC.
- [x] 3.3 Complete the cutover by deleting v1/v2 service code, generated bindings, RPC paths, and conversion helpers. Update Rust/runtime docs for the guest compatibility boundary and coordinated host/agent/helper upgrade and rollback. Verify no runtime/agent legacy calls remain and `nestlet.host.v1` descriptors, CLI configuration/flags and TypeScript API are unchanged.

## 4. Fixture and end-to-end conformance

- [x] 4.1 Rebuild the static helper and v3 Linux agent and regenerate the existing control and network fixtures with the documented pinned tools and inputs. Update the control fixture builder’s agent hash, the host smoke’s pinned initramfs identity, and the fixture README's generated-protocol comparison. Verify independent rebuild checksums; keep the readiness-only fixture and scopes unchanged. Use the old verified control fixture for a negative v3 host check: readiness succeeds, negotiation fails, and owned resources are removed without running a command.
- [x] 4.2 Run `scripts/test-verify.sh`, `scripts/verify.sh local`, and strict OpenSpec validation after the cutover. On Linux x86-64/QEMU/KVM run the real lifecycle case, `guest_conformance` in the documented namespaces with the v3 guest and moved helper, and host gRPC, CLI, foreground and statistics smokes. State exact fixture identities, unsupported capabilities and any cases not exercised. Make no claims for Darwin or other backends.

## Workflow follow-up

- Review `guest-control` scenarios and the Rust crate/guest wire breaks before implementation. This proposal authorizes no deployment.
- Synchronize or archive through OpenSpec only after implementation review. Installing, publishing or replacing an active host is separate work.
