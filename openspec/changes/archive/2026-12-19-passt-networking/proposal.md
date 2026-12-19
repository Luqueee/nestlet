# Proposal

## Why

A machine's NAT network was QEMU user-mode networking (slirp). It maps its gateway `10.0.2.2` to the host's loopback, so a networked guest reached every service on the user's `localhost`. It was also off by default: `nestlet run --network` or `Network.nat()` needed `"nat": true` in `host.json` and a service restart. The owner decided on 2026-12-19 to serve NAT with passt, with the loopback mapping off, and to allow NAT by default.

## What Changes

- NAT is served by one `passt` process per NAT machine, started by the host; QEMU joins it over a Unix socket (`-netdev stream`). The guest keeps the addresses it always had (`10.0.2.15/24`, gateway `10.0.2.2`, resolver `10.0.2.3`), so no guest image changes.
- The guest reaches the outside (including the host's own LAN addresses) but not the host's loopback.
- `nat` in `host.json` defaults to `true`; `"nat": false` forbids NAT. A new optional `passt` key overrides its path. A machine still starts offline unless its plan asks for NAT.
- The host reports `nat_network` only when NAT is allowed and passt is found. A NAT request otherwise fails with `failed_precondition` naming the cause.
- `nestlet setup` lists passt as an optional prerequisite.
- The passt of a machine ends with it on every path (destroy, failed start, host death); the dead-host sweep also kills an orphaned passt.

## Impact

Hosts need the `passt` package for NAT. Host forwards bind in passt, so a taken port is reported with passt's wording.
