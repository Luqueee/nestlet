## Why

The TypeScript client is tested against in-process fake servers and by a manual smoke that needs QEMU/KVM, so no automated check exercises it against the real `nestlet-host`. A probe with a real host and placeholder assets showed that this is possible without a VM, and that when preparation fails in the host the client reports `Workspace renewal failed` while its last observed state stays `starting`. The cause was not investigated.

## What Changes

- Add a test suite that runs the built `nestlet-host` with placeholder assets and a stand-in that never boots a guest, connects the client through a borrowed `socketPath`, and checks wire compatibility and failure behavior.
- Run it in pull-request CI and in the local verification, failing rather than skipping when the host binary is expected but missing.
- Expose the host's failure reason on the lease: `status.primaryFailure` and `cleanupFailure` become a named kind (`preparation`, `workspace-start`, ...), the status is refreshed before a lease is failed, and the error says what the host reported. The host's diagnostic text stays hidden.
- Not covered: starting a guest, a private launched host (the client requires accessible `/dev/kvm` before spawning it), and the real QEMU smoke, which stays manual.

## Capabilities

### Modified Capabilities

- `typescript-workspace-client`: client behavior is verified against the real host without a VM.

## Impact

`packages/client` (`WorkspaceStatus` failure types, lease failure reporting, tests), the CI workflow, `scripts/verify.sh` and development docs. No runtime or protocol change. `primaryFailure` was a string such as `Nestlet failure kind 1`; it is now the union `WorkspaceFailure`.
