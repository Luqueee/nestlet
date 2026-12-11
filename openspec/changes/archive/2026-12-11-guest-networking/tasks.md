# Tasks

## 1. Network feasibility and fixture

- [x] 1.1 Verify the chosen QEMU build has user-mode networking and the fixture kernel can support its NIC; document versions and guest network prerequisites.
- [x] 1.2 Extend the controlled guest fixture with deterministic NIC and resolver setup, preserving its existing process and control smokes; produce and verify reproducible fixture checksums.
- [x] 1.3 Prove that bounded local DNS and host test endpoints are reachable from the guest without modifying host-wide DNS or firewall configuration; stop and revise the design if the route is unavailable.

## 2. Workspace connectivity and forwarding

- [x] 2.1 Add an internal, opt-in networking configuration; keep disconnected workspaces unchanged and document required guest configuration.
- [x] 2.2 Attach QEMU user-mode networking and implement explicit pre-start IPv4 loopback TCP forwarding without race-prone temporary-port reservation, reporting the real listener and binding errors.
- [x] 2.3 Integrate forwarding with owned workspace startup, partial-failure cleanup and stop; add deterministic tests for defaults, invalid configuration, port collision and concurrent-instance isolation.

## 3. Cooperative proxy

- [x] 3.1 Define and implement opt-in proxy environment merging for guest process starts, preserving explicit process values, case-aware behavior and secret-safe diagnostics; add focused tests.
- [x] 3.2 Document the cooperative-only behavior, guest-visible proxy addresses and the separate future Docker daemon/container settings; do not claim forced routing.

## 4. End-to-end verification and documentation

- [x] 4.1 Add controlled local DNS, HTTP, certificate-validated HTTPS, recording HTTP/CONNECT proxy and guest API test fixtures with bounded waits and owned cleanup.
- [x] 4.2 Run the opt-in real QEMU/KVM test for DNS, direct and proxied HTTP(S), API forwarding, missing service, collision, two instances and cleanup; exercise missing prerequisites and record exact environment and fixture hashes.
- [x] 4.3 Run applicable focused tests and repository local verification, and document results, platform scope, limitations and the distinction between control, networking and application readiness.
