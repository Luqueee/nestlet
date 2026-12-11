# Proposal

## Why

Nestlet can start and observe guest processes, but its QEMU guest has no network. Services cannot be reached from the host and workloads cannot use DNS or HTTP(S), including through a proxy.

## What Changes

- Add an explicitly selected guest networking mode while preserving the existing disconnected default.
- Provide guest outbound TCP and DNS, and explicitly configured host-loopback TCP forwarding to a guest service, initially for the existing Linux/QEMU/KVM target. Keep guest readiness separate from network and application readiness.
- Allow caller-supplied HTTP(S) proxy settings to be provided to cooperating guest processes; describe their limits and do not claim mandatory proxying or unrestricted UDP support.
- Give networking resources and failures the same instance ownership, bounded lifecycle and truthful cleanup as the workspace. Test concurrent instances, port collisions and partial failure.
- Specify a local, opt-in real-guest verification covering DNS, HTTP, HTTPS, a proxy and an API in the guest; retain deterministic tests and document evidence per host.
- Design the boundary to permit future Docker-in-guest and other hosts, without claiming either works today.

## Capabilities

### New Capabilities

- `guest-networking`: Opt-in guest connectivity, host-to-guest service forwarding, cooperative proxy configuration, instance ownership and verification scope.

### Modified Capabilities

- None. Existing workspace lifecycle and guest-process requirements remain in force.

## Impact

- `nestlet-runtime`: QEMU network configuration, owned forwarding and lifecycle integration; `nestlet-agent` and control protocol only if guest configuration requires them.
- Guest fixture and integration tests need network support and local test services. Configuration and APIs remain internal and are subject to review.
- Out of scope: Docker engine or Compose integration, OCI images, mandatory network policy, TLS interception, public stable SDK, other operating-system implementation, and claims of isolation or supported platforms beyond actual evidence. Docker and proxy enforcement require separate designs and tests.
