## 1. Wire contract and local transport

- [x] 1.1 Promote the draft proto into the Nestlet runtime build, document the launcher inputs and private socket, and verify descriptor generation plus a unary round trip from Bun over the Unix socket. Do not register a Luqu public API in this change.

## 2. Ownership and lifecycle

- [x] 2.1 Implement bounded admission, Start/Inspect/Renew/Release and lease expiry. Verify duplicate and conflicting requests, release-before-start, full capacity, and renewal versus expiry with deterministic time and a controlled acquisition worker.
- [x] 2.2 Drive verified preparation, forwarding, workload observation and owned cleanup through the existing Nestlet runtime. Verify cancelled in-flight acquisition, no published endpoint after release, and cleanup retry preserving the primary failure. Document the host-crash exclusion and distinguish protocol deadlines from confirmed cleanup.

## 3. Real integration verification

- [x] 3.1 Run an ignored QEMU/KVM smoke using the pinned fixture and a local OCI service: start, inspect, probe HTTP, renew, release and confirm no owned workspace remains. Exercise expiry during acquisition and independent endpoints for parallel workspaces. Record actual results.
- [x] 3.2 Run `scripts/test-verify.sh`, `scripts/verify.sh local` and strict OpenSpec validation after the implementation.

Verification evidence: `real_qemu_host_grpc` passed with the pinned control
initramfs (`13c0fb1a…`) and a rebuilt static OCI helper. The launcher test
observed lease expiry while `mkfs.ext4` was gated, then confirmed cleanup after
the gate opened. Two concurrent workspaces served distinct HTTP responses on
different loopback ports; release closed each owned listener and left the
shared cached disk. The Bun transport smoke and five existing real-QEMU
regressions passed. Separately, two offline builds of the HTTP-capable OCI
fixture in the pinned builder produced identical `SHA256SUMS`.

## Workflow follow-up

- Integrate the Luqu provider in a separate change once the host contract passes the transport and ownership tests.
- Sync and archive after review.
