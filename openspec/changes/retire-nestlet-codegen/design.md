# Design

## Context

The inventory (task 3.4 of `converge-workspaces-on-machines`) found 22 SDK-side decisions. Twelve are rules the host also enforces (mount paths, volume names, process argv/env/cwd/user, build plan, timeouts, network plan, platform, resource ranges, file bounds, source combinations); seven are language ergonomics; four need a host-side policy decision.

## Decisions

- The host wins every divergence. Where the SDK is stricter, the SDK stops refusing.
- Removing a duplicated rule changes the error a caller sees from a local `ConfigError` to the host's `INVALID_ARGUMENT` or `FAILED_PRECONDITION` reason. This is accepted: there are no known external callers, and the shared scenarios assert host reasons and metadata.
- A size ceiling the host reports in `NegotiateCapabilities` (for example file and archive limits) may still short-circuit a large upload before it is sent; that saves bandwidth and returns the same reason as the host.
- Capability gates stay until older hosts are known not to exist; they are negotiation, not validation.
- Reduce the generator to models and the reason table only when the ergonomic layer is hand-written in both SDKs and both pass the shared conformance scenarios and the real rig; the crate stays as that minimal generator.

## Ergonomic layer without `nestlet-codegen` (task 3.1, for review)
Size of what the generator emits today (generated lines, excluding protobuf output): about 1,600 in the TypeScript facade (`machines_ops.ts` 659, the rest builders, models, plans, capabilities and the reason table) and about 2,300 in Go (`machines_ops_gen.go` 953, 34 operations; builders 193; plans 319; support 329).

- **Chosen direction (maintainer's answer, to be confirmed in review): a minimal generator.** It keeps emitting only what is a pure function of the protos: reply models (field lists, flattening, state gates) and the reason table. Builders, plans, operations (timeouts, retries, streaming, gates) become hand-written code in each SDK on top of a small shared call helper.
- **Why not hand-write everything:** models and the reason table are long, mechanical and the likeliest to drift from the protos; a drift check (`npm run generate` / `make generate` plus a clean-tree CI step) already guards them.
- **Why not keep everything generated:** the generator's remaining weight is the plan emitters and the builder rules that this change moved to the host; its annotations (`nestlet.field`, `nestlet.method`, `nestlet.handle`) are the part nobody can read at the call site.
- **Spike (the acceptance of 3.1):** hand-write the `volumes` operations (create, open, list, remove; the smallest family with a gate, a handle and a typed error) in the TypeScript SDK, delete their generated counterparts, and compare: lines, readability at the call site, and that shared conformance and the unit tests pass unchanged. The result decides whether Go follows the same shape. The spike is not merged as a half state: either the whole TypeScript `volumes` family is hand-written with its generator output removed, or the spike branch is dropped.
- **Spike result (TypeScript, `volumes`):** the three operations are hand-written in `src/machine/volumes.ts` (about 55 lines with imports and the reference helper) and the generator no longer emits them (26 generated lines removed from `machines_ops.ts`); the public types still come from the generator. A temporary list in the TypeScript emitter (`HAND_WRITTEN`) marks the operations to skip; Go is untouched and still generates them. The 254 TypeScript unit tests pass without edits (one caught a first draft that checked the capability before validating the reference, as the old code did not); lint and `tsc` are clean; shared conformance passes against the fake host. Reading it: the hand-written family is about twice the size of the generated one because it carries its own helper and imports, but it is plain code a reviewer can follow and change without the generator; the generator cost is the shim (about 25 lines) and the fact that every hand-written family needs the same shim until the generator is gone. Not measured: the real rig, Go, and the larger families (builders, streaming, process), where the hand-written layer will not be this small.
- **Not decided here:** whether the `nestlet.*` options survive after the spike (see open questions); the generator is reduced only by task 3.4.

## Final shape of the generator (tasks 2.3, 3.3 and 3.4, for review)
The spikes and the hand-written families of task 3.2 settled the direction: the operations, builders and plans are plain code in each SDK, the models and the reason table stay generated. The generator is therefore reduced, not deleted.

- **Kept (generated):** reply models with their wire converters (TypeScript `facade/*.ts` models and `*_wire.ts`, Go `model/`), the Go alias file, and the reason table of both SDKs.
- **Removed from the generator (task 3.4):** the operation, builder, streaming, plan and handle emitters (TypeScript `ops*`, `plans.rs`, `builder.rs`, templates `ops.ts.j2`, `builder.ts.j2`, `interface.ts.j2`, `handle.ts.j2`; Go `ops*`, `plans.rs`, `support.go.tmpl`) and the `HAND_WRITTEN` and `hand_ops` shims, which have nothing left to skip. About 4,900 of the crate's 8,300 lines.
- **Removed from the protos (task 2.3):** the annotations only those emitters read: `nestlet.method`, `nestlet.builder`, `nestlet.plan`, `nestlet.handle`, the validation options of `nestlet.field` and the field options of builders and plans (setter, accepts, requires, from, and similar). The model options stay. `buf breaking` needs the removed field numbers and names reserved.
- **Hand-written in addition (task 3.3, before the reduction):** the TypeScript public interface types of the operations (`machines_api.ts`, `machines_builder.ts`, today generated from the operation annotations), the TypeScript `negotiator`, and the Go `support_gen.go` helpers (today a static template).
- **Fixtures and goldens:** `rigs.proto` and `widgets.proto` and their goldens shrink to models and reasons; the committed SDK output stays checked by `check-generated`.
- **Not decided:** whether `api_description` (the descriptor dump the generator reads) survives; it does as long as the generator reads descriptors.

## Open questions

- Whether deadlines derived from the host's start timeout should be published as a capability.
- Whether the `nestlet.field`, `nestlet.method` and `nestlet.handle` options and `api_description` survive in any form.
