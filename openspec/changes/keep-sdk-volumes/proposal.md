# Proposal

## Why

With the embedded runtime, the TypeScript `Volume` operations that need no client do not work in SDK 0.9.0. The runtime closes right after `Volume.create`, so the registration is gone before the next call. Observed with the published package on Linux x86-64:

| After `Volume.create('data')` | Result |
| --- | --- |
| `Volume.open('data')` | `not-found` |
| `Volume.remove('data')` | `not-found` |
| `Machine.start(..., { mounts })` with the returned volume | `not-found` |
| `Volume.create('data')` again | succeeds instead of `already-exists` |
| A directory the runtime created | already deleted |

The volumes example in the TypeScript README follows these steps.

## What Changes

- The default TypeScript operations keep their embedded runtime open while a volume they created is registered, as they already do for machines and memory snapshots.
- A unit test covers that lifetime without a virtual machine, and the embedded test covers it with one.
- The TypeScript README states what keeps the runtime open and which volume directories survive it.

Unchanged: `createNestletClient`, external hosts (`NESTLET_SOCKET`), Go, Python, the protocol and the host. A directory that the runtime created still disappears when the runtime closes.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `sdk-embedded-runtime`: adds how long the default operations keep their runtime.

## Impact

- `sdks/typescript/src/machine/local.ts`, `machine/index.ts`, `client/index.ts`.
- `sdks/typescript/test/unit/machines/`, `test/conformance/embedded.test.ts`.
- `sdks/typescript/README.md`. npm shows the change at the next SDK release.
- A process that creates a volume and never removes it keeps the runtime open until it exits.
