## 1. Review
- [ ] 1.1 Review the names (`abandon`, observer type, `open`) and the conformance vocabulary (`retry`) with maintainers before implementation.

## 2. SDKs
- [ ] 2.1 TypeScript: `client.machines.open(id)` returning a read-only observer, and `machine.abandon()`; unit tests against the fake host.
- [ ] 2.2 Go: `client.OpenMachine(ctx, id)` returning a `MachineObserver`, and `Machine.Abandon()`; unit tests.

## 3. Conformance
- [ ] 3.1 Add `abandon`, `open` and the `retry` modifier to the scenario schema, the README and both runners.
- [ ] 3.2 Add `machines.abandon-is-reclaimed` (real) and run it on a real host in both SDKs.

## 4. Closure
- [ ] 4.1 Document both calls in the SDK READMEs; run strict OpenSpec validation and the standard checks.
