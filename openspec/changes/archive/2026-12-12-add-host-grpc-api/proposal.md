## Why

Nestlet's consumer API is Rust-only. Luqu needs a local transport that exposes workspace ownership and cleanup without embedding Rust, speaking the guest control protocol, or treating a microVM as a Docker container.

## What Changes

- Specify a versioned unary gRPC service on a private Unix socket, with one Nestlet host process per Luqu session.
- Define start, observation, lease renewal and release for a service running in an OCI-backed workspace, including lost responses, late starts and incomplete cleanup.
- Compile the host wire contract from `crates/nestlet-runtime/proto/workspaces.proto`, independently of the guest build.

## Capabilities

### New Capabilities

- `host-workspace-api`: host-side workspace control for local callers, including lease expiry and release confirmation.

### Modified Capabilities

None. The existing Rust API, guest control protocol and OCI cache semantics are unchanged.

## Impact

- Nestlet will expose a new host protocol and local service. The guest protobufs are not part of this interface.
- Luqu can adopt the interface through its existing resource provider and lease contracts in a separate change. No changes to Compose, Docker, the test runner or Luqu's public API are proposed here.
