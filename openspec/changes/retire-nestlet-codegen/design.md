# Design

## Context

The inventory (task 3.4 of `converge-workspaces-on-machines`) found 22 SDK-side decisions. Twelve are rules the host also enforces (mount paths, volume names, process argv/env/cwd/user, build plan, timeouts, network plan, platform, resource ranges, file bounds, source combinations); seven are language ergonomics; four need a host-side policy decision.

## Decisions

- The host wins every divergence. Where the SDK is stricter, the SDK stops refusing.
- Removing a duplicated rule changes the error a caller sees from a local `ConfigError` to the host's `INVALID_ARGUMENT` or `FAILED_PRECONDITION` reason. This is accepted: there are no known external callers, and the shared scenarios assert host reasons and metadata.
- A size ceiling the host reports in `NegotiateCapabilities` (for example file and archive limits) may still short-circuit a large upload before it is sent; that saves bandwidth and returns the same reason as the host.
- Capability gates stay until older hosts are known not to exist; they are negotiation, not validation.
- Retire the generator only when the ergonomic layer is replaced and both SDKs pass the shared conformance scenarios and the real rig with no generated facade.

## Open questions

- Hand-written layer per SDK or a minimal generator for models, builders and the reason table.
- Whether deadlines derived from the host's start timeout should be published as a capability.
- Whether the `nestlet.field`, `nestlet.method` and `nestlet.handle` options and `api_description` survive in any form.
