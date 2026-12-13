# Proposal

## Why

The default CI never boots a VM. Ignored real-QEMU tests can regress without an automatic signal, despite covering guest control, networking and OCI preparation.

## What Changes

- Add an explicitly dispatched real-VM verification workflow and a reproducible entry point for the existing integration tests and their prerequisites.
- Keep this workload out of pull requests. Report missing prerequisites and skipped or failed tests as failures, not successful coverage.
- Document the runner, fixture and isolation requirements and the coverage actually exercised. The repository currently has no registered self-hosted runner; provisioning one is outside this change.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `repository-verification`: define an opt-in real-VM verification path and its reporting and safety constraints.

## Impact

GitHub Actions, runtime integration-test orchestration and developer documentation. Requires a dedicated isolated Linux x86-64 runner with KVM and pre-provisioned fixture inputs; it does not change runtime or client APIs.
