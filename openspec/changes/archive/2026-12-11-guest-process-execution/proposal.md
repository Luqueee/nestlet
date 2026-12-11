# Proposal

## Why

Nestlet can start and stop a guest but cannot yet run a command or observe a service inside it. A general process capability is needed for applications and development environments as well as tests, without tying it to Docker or a particular workload.

## What Changes

- Add an internal guest process capability to start a command with explicit arguments, working directory and environment, observe binary stdout and stderr and obtain its termination result.
- Support concurrent short-lived commands and long-lived services, bounded streaming, explicit termination and truthful errors on guest or control-channel loss.
- Make service logs easy to consume: inherit host stdout and stderr by default, allow explicit ignore or byte callbacks configured before start, and bound collected command output. These are behavior requirements for the internal capability, not a stable SDK declaration.
- Extend the controlled guest fixture and host-to-guest control protocol while preserving the existing guest-confirmed workspace lifecycle contract.
- Evaluate the previously chosen gRPC and Protocol Buffers approach over the actual virtio-serial channel before committing implementation to it. Record the evidence and stop for review if it cannot meet the contract.
- Verify the capability with deterministic tests and an opt-in real QEMU/KVM guest smoke; document the host, prerequisites and limitations actually exercised.
- Do not add a stable public SDK, generic driver interface, OCI image workflow, Docker management, networking or an isolation guarantee in this change.

## Capabilities

### New Capabilities

- `guest-processes`: Start, observe and stop processes owned by a guest workspace, with explicit output and failure semantics.

### Modified Capabilities

- None. The existing `workspace-lifecycle` contract remains in force; readiness still signifies only that the guest control service is ready, not that any application is ready.

## Impact

The existing Rust runtime, its controlled guest fixture, protocol definitions, tests and documentation are affected. A guest executable, shared protocol package or new workspace member may be necessary, but their boundaries, dependencies and API are proposed rather than approved by this artifact; they require human review under the architecture policy. Host and guest communication and process lifecycle are not a security boundary.
