# Design

## Context

`sdks/typescript/src/machine/local.ts` runs every default operation inside a `Session` and closes the runtime when no operation is active, no machine is adopted and no memory snapshot is recorded. Volume registrations live in the runtime, and nothing records them.

A patched copy of the published 0.9.0 package that also counted volumes passed: create, open, duplicate name, mount, guest write, remove. It exited on its own with a volume still registered. Without any change to exit handling, a process that exited with a registered volume, using an explicit client it never closed, left none of the volume's files in the data directory.

## Goals / Non-Goals

**Goals:** the requirement in the spec delta, with a test that runs in CI without KVM.

**Non-Goals:**

- Keeping managed volume data after the runtime closes. `Ephemeral state by default` allows only images and disk snapshots to remain.
- Persisting registrations between runs.
- Tracking volumes that the runtime creates by itself, such as the copies of `volumeMode: 'copy'`. Their machine or snapshot already holds the runtime.

## Decisions

**Record volume IDs in the session.** Add `volumeCreated(id)` and `volumeRemoved(id)` to the lifecycle hooks, next to the snapshot ones, and require the set to be empty before closing. A failed create or a refused remove records nothing.

- Keeping one runtime for the whole process would also fix it, but changes when every resource is released and leaves the engine running after the last one.
- Moving volume storage to the data directory changes the persistence contract and needs ownership rules between concurrent programs.

**Close after the last volume is removed.** `shared-directory-volumes` says a removed volume's directory stays at its reported path. An embedded runtime cannot keep that after it closes, and `createNestletClient().close()` already deletes it. The alternative, holding the runtime for the rest of the process once it has created a managed directory, would keep the path readable but never close it. Callers who need the files supply `path`.

**Test through the connector.** `localMachines` takes an optional host connector that defaults to the embedded one. The unit test passes a connector to the existing fake host and counts connections and closes. A real runtime cannot replace it in CI, which has no job for `test/conformance/embedded.test.ts`.

## Risks / Trade-offs

- [A long-lived program that never removes volumes keeps the engine loaded] → the README says volumes keep the runtime open.
- [Code that relied on `Volume.create` closing the runtime] → there is no use for such a volume in 0.9.0.
- [A caller reads a managed directory after removing the last volume] → the spec scenario and the README say it is deleted.
