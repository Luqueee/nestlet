# Proposal

## Why

OCI parsing and extraction live inside `nestlet-runtime`, so the in-guest OCI helper depends on the crate that also owns the host VM lifecycle. Guest control also requires two active services: v1 handles commands in the controlled guest and stop requests; v2 adds workspace execution, foreground I/O, and DNS. Separate the image library from VM orchestration and give the runtime and agent one guest control contract before introducing another backend or guest OS.

## What Changes

- Extract the existing OCI layout verification, bounded input staging, and materialization into `nestlet-images`. Move `nestlet-oci-prepare` to that crate. Keep preparation VM orchestration, the prepared-disk cache, and the host's catalog in `nestlet-runtime`, which owns those resources. Preserve Linux/amd64 image selection, limits, extraction policy, disk format, metadata, cache rules, and the rule that image commands never run implicitly.
- **BREAKING (Rust):** callers of standalone OCI helpers and types import them from `nestlet-images`, not `nestlet-runtime`. Build the helper with `-p nestlet-images --bin nestlet-oci-prepare`; its name and guest invocation stay the same.
- **BREAKING (guest wire):** replace `nestlet.control.v1` and `.v2` with one `nestlet.control.v3` service. Negotiate version, guest platform, and capabilities once per connection. Make the execution root explicit; preserve process observation, stop, foreground I/O, proxy and workspace DNS semantics. Reject incompatible guests and unsupported requests without falling back or starting a workload.
- Isolate Linux guest transport and OS-specific behavior from the v3 service code, retaining virtio-serial and the existing Linux filesystem and process behavior. Introduce no Darwin module, second backend, image source, or platform support claim.
- Keep host gRPC `nestlet.host.v1`, CLI flags, TypeScript API, and host JSON unchanged. Installing or releasing the matching host, agent, and helper is separate from implementing the change.

## Capabilities

### New Capabilities

- `guest-control`: a single versioned guest control session with explicit platform, execution roots, and capability gates; transport readiness is not control or application readiness.

### Modified Capabilities

None. The OCI extraction changes Rust ownership and the helper build target, not the existing `oci-workspaces` behavior. `guest-processes` and `guest-networking` remain the behavioral contracts behind the new wire.

## Impact

Adds one workspace member, `nestlet-images`, carrying code and tests actually moved from `nestlet-runtime`. Changes `nestlet-protocol` and its runtime and agent consumers, Cargo metadata and architecture policy, local Rust imports, the helper build, and pinned control guest fixtures. The existing conformance suite remains the acceptance baseline. Old v1/v2 guest agents require a matching older host or a rebuilt v3 fixture; no guest-wire adapter or automatic rollback is provided. Production behavior is still verified only on Linux x86-64 with QEMU/KVM.
