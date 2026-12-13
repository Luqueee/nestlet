# Design

## Scope

Use a separate manually dispatched GitHub Actions workflow on a dedicated, isolated self-hosted Linux x86-64 KVM runner. Do not trigger it on pull requests or execute untrusted PR code on that runner; restrict the dispatched ref to the protected main branch in the job itself. The repository currently has no registered runner, so a queued or absent run is not evidence of success. Provisioning, permissions and protection of the runner are operator responsibilities.

## Execution

Create one documented entry point that checks KVM, QEMU, required tools and explicit fixture inputs before running the existing real-backend cases. Reuse the existing fixture builders and namespace wrapper rather than inventing alternative test behavior. Run the readiness and legacy-control cases and the aggregate guest conformance suite, including its network and OCI cases, as well as other applicable QEMU-specific ignored cases; enumerate exact commands and inputs in implementation after inspecting the harness. Run in isolated namespaces as required, serialize cases where shared resources require it, and bound the job runtime. Missing fixtures, unsupported capabilities, skipped requested cases, timeouts and nonzero exits fail the run. Preserve logs and identify the tested revision, environment, commands and scope.

The fixture inputs must be explicitly provisioned and their provenance and integrity documented; do not silently download unpinned binaries or substitute mock guests. Avoid caching sensitive host state. Cleanup must run on failure as well as success; isolation must not depend solely on cleanup of a persistent shared runner.

## Trade-offs

Manual dispatch keeps PR latency unchanged but provides no automatic signal unless someone runs it; this change does not claim coverage before a successful real run. A dedicated ephemeral runner is preferable to a persistent shared machine because the tests exercise privileged networking. Automatic main scheduling may be added after a runner and fixture lifecycle are operational; it is not part of this proposal.
