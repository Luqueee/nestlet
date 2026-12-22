# Design

## passt

Started by the host with `--foreground --quiet --one-off --ipv4-only --no-map-gw --socket <instance dir>/passt.sock --pid <instance dir>/passt.pid`, `--address 10.0.2.15 --netmask 24 --gateway 10.0.2.2 --dns 10.0.2.3 --dns-forward 10.0.2.3 --udp-ports none`, and `--tcp-ports <host ip>/<host port>:<guest port>` per forward (`--tcp-ports none` without). Only options that Debian 13's passt (2025-05) and current passt (2026-12) both accept are used; `--no-map-gw` is the common spelling of "do not map the gateway to the host loopback" (`--map-host-loopback` is not used).

- `--dns-forward 10.0.2.3` sends guest queries to the host's first resolver; a loopback stub resolver (systemd-resolved) works. `--dns 10.0.2.3` advertises it to DHCP guests.
- QEMU: `-netdev stream,id=net0,server=off,addr.type=unix,addr.path=<socket>` (QEMU 7.2 or later), which works with QEMU 10 and 11; no native `-netdev passt` is needed.
- Ready means the pid file is non-empty: passt creates its socket before it binds the forward ports, and writes the pid file after. A passt that exits first fails the start with its own message (`Listen failed for HOST TCP port ...`).
- `--one-off`: passt ends when QEMU disconnects.

## Host loopback for lab tests only

`nestlet_vmm::NetworkConfig::host_loopback` (default `false`) replaces `--no-map-gw` with `--map-host-loopback 10.0.2.2`, which both passt generations accept. The host's machines never set it, so no CLI or SDK caller can reach the host's loopback. The runtime conformance cases that serve DNS, HTTP or a proxy on the host's `127.0.0.1` for the guest (`workspace_network_offline`, `workspace_default_dns`, `local_dns_http_https_and_proxy`, `default_dns_forwarder`, `guest_oci_preparation`) set it, so their fixtures keep working unchanged. The conformance harness now requires `passt` on `PATH`, like `qemu-system-x86_64`: without it every network case would skip, and `bun run test:vm` fails on a skip.

## Lifecycle

passt is spawned by the same spawner thread as QEMU (`PR_SET_PDEATHSIG`), is owned by the `QemuMachine` (killed and reaped when it terminates or drops, including a launch that fails after passt started), and is recorded in `machine.owner` as a second pid and start time after the machine's. The sweep of a dead host kills each recorded process only while its pid and start time still match.

## Configuration

`nat` (default `true`), `passt` (optional path). `Nat` in the machines service is `Available`, `Forbidden` or `NoPasst`; the refusals are `nat network is forbidden by this host: remove "nat": false from host.json` and `nat network needs passt, which this host does not have: install the passt package`. `QemuBackend` offers a user network only with a passt; bridge machines never need it.

## Risks

- The LAN is still reachable, and so are services bound to the host's non-loopback addresses.
- IPv4 only (`--ipv4-only`), as the guest was.
- The host needs a default route: passt takes the guest gateway and outbound interface from it.
- A passt older than 2025-05 is untested.
