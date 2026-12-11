# Design

## Context

`qemu/launch.rs` currently supplies `-net none`, KVM and Unix-specific control transport. The guest control channel is virtio-serial and is not an application network. The current fixture launches an agent but does not configure a network. Lifecycle readiness only establishes guest control readiness; it does not establish application readiness. See `proposal.md` for scope.

## Goals / Non-Goals

**Goals:** Reuse the current workspace, process and resource ownership boundaries; retain the disconnected default; provide a small, testable Linux vertical slice with an external cooperative proxy; keep the interface independent of QEMU command syntax.

**Non-Goals:** A stable SDK, a new runtime driver or crate, Docker or Compose, OCI images, transparent interception, proxy authentication design, a network firewall or a security-isolation guarantee. Cross-platform operation is a target for subsequent work, not an outcome of this change.

## Decisions

### 1. User-mode QEMU network, opt-in

Use QEMU user-mode networking and a guest NIC for an explicitly networked workspace; keep `-net none` otherwise. It avoids requiring host TAP setup or elevated privileges, supports DHCP, outbound connections and explicit forwarding, and fits the one-backend architecture. It is not a network security policy. The guest image or fixture must configure its NIC and resolver: attaching a NIC alone does not establish connectivity. Keep this configuration's ownership explicit; the first fixture may configure it in its init without promising that arbitrary images do so automatically.

Use the existing QEMU launch and lifecycle modules, not a speculative driver. Decide whether agent or protocol changes are necessary only after inspecting the fixture and proving guest configuration; do not make control readiness depend on network availability. Missing QEMU network support or guest prerequisites must produce an actionable error or a failed connectivity test, never a false readiness result.

### 2. Loopback-only host forwarding

Configure each TCP rule before QEMU starts using QEMU's user-network forwarding; the caller specifies the host loopback address and port and guest address and port. Report the endpoint only when the owned QEMU listener has actually been established, and report binding collisions. Do not bind a temporary port, close it and assume QEMU can claim it: that has a race. Automatic port allocation is deliberately not promised until a race-free ownership/endpoint discovery mechanism is proven.

A forwarded listener is not proof that the guest application is listening. Give QEMU ownership of its own forwarding rules; tie termination, cleanup and partial-failure reporting to the existing workspace lifecycle. Rules are instance-specific. A failure to bind one rule must not affect a different process or workspace. IPv4 loopback is the first verified case; do not imply IPv6 or wildcard listening support without a separate test and decision.

### 3. Cooperative proxy, not enforcement

Allow a caller-provided HTTP(S) proxy endpoint to be injected into opted-in guest process environments before start. Preserve the current explicit environment model: explicit process values win over injected values, no ambient host proxy credentials are copied automatically, and errors/logs must not print secrets. Verify exact case and precedence for uppercase/lowercase variables and `NO_PROXY`; avoid inventing a universal interpretation for clients. The endpoint must actually be reachable by the guest: host `127.0.0.1` is not guest `127.0.0.1`.

HTTP proxy and HTTPS CONNECT are supported only by cooperating software. An application can ignore environment settings, and DNS, other TCP protocols and UDP are not controlled by this feature. Mandatory egress enforcement needs a separate threat model, design and real tests at a boundary the workload cannot reconfigure; it must fail closed if unavailable. TLS interception and installing a CA into arbitrary images are not part of this proposal.

### 4. Docker boundary

Docker will run as a guest workload if later implemented. Do not expose or reuse the host Docker socket. Docker daemon registry traffic, container/build proxy configuration and application behavior are distinct; Docker documents separate daemon and client proxy configuration. A future change must account for guest DNS, daemon, containers, network namespaces and Compose together. This proposal establishes no Docker support and does not prove its traffic respects a proxy.

### 5. Portable direction, honest evidence

Keep policy expressed in host-independent terms, but use the current Linux/QEMU/KVM implementation and fixture first. macOS/HVF and Windows/WHPX require actual porting of the Unix-specific runtime, QEMU availability, guest binaries and tests; QEMU supporting a host is not Nestlet support. Do not silently fall back to software emulation as an equivalent security boundary. Do not add a driver interface solely for hypothetical backends.

### 6. Verification

Use deterministic unit tests for arguments, default-disabled behavior, environment merging, collision/error handling, resource ownership and isolation of two instances. Build the fixture reproducibly with guest NIC and resolver support. Use bounded local DNS, HTTP, HTTPS with a test CA, a recording HTTP CONNECT proxy and a guest API; test server startup and teardown must be owned and deterministic. Verify network and API endpoints independently of the guest control readiness signal. Avoid depending on the public internet in CI; prove the local DNS route is reachable from the guest rather than assuming QEMU's DNS address configures an upstream server.

Run an opt-in real QEMU/KVM guest test, including guest DNS lookup, direct HTTP, certificate-validated HTTPS, proxy HTTP and HTTPS, host-to-guest API, port conflict, two instances and cleanup. Exercise the absence of prerequisites explicitly. Keep credentials and temporary certificates out of logs. Record host, QEMU, guest and fixture versions. Additional platform and Docker checks need their own environments and approvals.

## Risks / Trade-offs

- User-mode networking can reach destinations without the proxy. This feature is connectivity, not a mandatory security control.
- QEMU build features, guest NIC support, resolver configuration and reachability of host-local fixtures must be tested rather than assumed; inability to meet these conditions blocks the affected phase.
- Fixed host ports can collide; the first design reports collisions instead of a race-prone automatic allocator. A higher-level ergonomic endpoint API is deferred, not claimed.
- Guest process access to the guest-visible host endpoint may expose host services depending on binding and host policy; document this and avoid claiming isolation.
- Local DNS and HTTP/HTTPS/proxy fixtures demonstrate these controlled cases, not arbitrary networks, HTTPS interception, Docker or other platforms.

## Sources

- [QEMU network emulation](https://www.qemu.org/docs/master/system/devices/net.html)
- [QEMU network options](https://www.qemu.org/docs/master/system/invocation.html#hxtool-5)
- [QEMU host platforms](https://www.qemu.org/docs/master/about/build-platforms.html) and [WHPX](https://www.qemu.org/docs/master/system/whpx.html)
- [Docker CLI proxy](https://docs.docker.com/engine/cli/proxy/) and [daemon proxy](https://docs.docker.com/engine/daemon/proxy/)
- [HTTP CONNECT, RFC 9110](https://www.rfc-editor.org/rfc/rfc9110.html#section-9.3.6)
