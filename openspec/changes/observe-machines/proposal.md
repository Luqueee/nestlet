# Proposal

## Why

Machine ownership is the host's reclaim mechanism: a machine lives while its owner stream is open and the host destroys it after the stream ends (measured: destroyed 3.1 s after the owner is killed, against an advertised bound of 6.25 s). That behavior is verified today only by a TypeScript test that kills a helper process (`owner-reclaim`). The neutral conformance suite cannot express it, so the Go SDK has no real-host evidence for it. The two missing pieces are small and useful on their own: a way for a client to stop keeping a machine alive without destroying it, and a way to look at a machine by id without owning it.

## What Changes

- Add to both SDKs an observer: open a machine by id for reading its state, with no owner stream and no power to change or destroy it. It is the existing `GetMachine` call; no wire change.
- Add to both SDKs an explicit way for the owner to stop keeping a machine alive (`abandon`): the SDK ends the owner stream and leaves the machine to the host's reclaim. It does not destroy the machine.
- Add to the conformance vocabulary a step that retries until it matches within a bound (`retry`), and the steps `abandon` and `open`.
- Add one real-host scenario: abandon a machine, observe it through a second handle, and see it reclaimed within the advertised bound.

No change to the wire, the host or the generated facade is expected.

## Capabilities

### New Capabilities
- `machine-observation`: observing a machine without owning it, and giving up ownership without destroying.

### Modified Capabilities
- None. The owner stream itself (`OwnMachine`) is specified by `host-workspace-api` and is unchanged.
