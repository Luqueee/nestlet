# Proposal

## Why

Developers and agents need one discoverable entry point for verification, including real-host conformance, without changing the existing local and integration gates.

## What Changes

- Add an explicit real-conformance mode to `scripts/verify.sh` that invokes `nestlet-rig run` and forwards its options and exit status.
- Document the entry point and test success, failure and option forwarding.
- Keep existing scripts, rig commands, and default local and integration verification behavior unchanged.

## Capabilities

### New Capabilities
- `verification-entry`: A single documented verification entry point including opt-in real-host conformance.

### Modified Capabilities
- None.

## Impact

Changes affect the verification script, its regression fixtures and developer documentation. Real conformance still requires configured rig nodes and can consume significant resources; it is never run by default.
