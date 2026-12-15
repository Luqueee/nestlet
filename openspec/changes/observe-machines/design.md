# Design

## Names

- `abandon` rather than `detach`. `detach` suggests the machine keeps running on its own; it does not. The host reclaims it within the advertised bound, so the name says what the caller gives up.
- The observer is a separate, smaller type (`MachineObserver` in Go, `observer` in TypeScript), not a `Machine` with features switched off. It has `id`, `state` and the rest of the observation fields and `refresh()`. It has no `exec`, `stop`, `destroy`, `fork` or `seal`, so it cannot be mistaken for an owner and the compiler says what it cannot do.
- Entry points: TypeScript `client.machines.open(id)` (the accessor already named `machines`); Go `client.OpenMachine(ctx, id)`. The conformance operation is `open`.

## Behavior

- `open(id)` calls `GetMachine` and returns the observer. An unknown or reclaimed id is `not_found`. It never starts an owner stream, so opening or closing an observer never changes the machine's lifetime.
- `refresh()` calls `GetMachine` again; a machine that is gone gives `not_found`. The observer does not invent a `destroyed` state: the error is the answer.
- `abandon()` on an owned machine cancels its owner stream and removes the machine from the client's close list, so closing the client no longer destroys it. After `abandon` the machine handle can still `refresh()`; calls that need ownership (`exec`, `stop`, `destroy`, `fork`, `seal`) keep working while the host has not reclaimed it, and fail with the host's own `not_found` afterwards. No SDK-side prohibition: the host is the authority.
- A single trusted local socket is the host's model: any client of the socket may observe a machine by id. Observation is read-only.

## Conformance vocabulary

- `abandon` (`on` a machine) and `open` (`args.id`, captures an observer).
- `retry` on any step: `{"retry": {"withinMs": <int or {"$var": ...}>}}`. The runner repeats the step every 200 ms until its `expect` or `error` holds or the bound passes, then reports the last mismatch. Used with `withinMs: {"$var": "host.machineLeaseMs"}` plus a small margin.
- Scenario `machines.abandon-is-reclaimed` (real): start, `negotiate`, `open` an observer, `abandon`, `refresh` the observer with `retry` until `not_found`; the machine is gone within the advertised bound.

## Risks

- The abandon timing depends on the host's grace; the scenario uses the advertised bound plus a margin, not the measured 3.1 s.
- `abandon` leaves a machine that nobody owns until the host reclaims it; a caller that wants it gone now calls `destroy`.
