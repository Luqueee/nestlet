## Why

`nestlet run` does not attach a network device, so the Debian guest has `apt` but cannot fetch packages. The CLI needs a per-run opt-in for trusted workloads without changing the disconnected default.

## What Changes

- Accept `nestlet run --network` with the configured default shell, or `nestlet run --network IMAGE [COMMAND] [ARG...]` for an explicit image.
- Carry the opt-in over host attachment and use the existing QEMU user-mode network with no host port forwards.
- Confirm that the host recognized the option; do not silently run an offline workspace when using an older host.
- Keep ordinary foreground runs, unary workspace RPCs and the TypeScript SDK unchanged. Do not add a bridge, an egress firewall, a proxy, or Docker-style port publication.

## Capabilities

### Modified Capabilities

- `workspace-cli`: allow per-run network opt-in, with the default image or an explicit image and command.
- `host-workspace-api`: recognize and acknowledge network opt-in on Attach while preserving existing behavior by default.

## Impact

CLI parsing, the host Attach wire and runtime driver, tests, and CLI documentation. Uses the existing guest-networking capability unchanged. The configured host and LAN may be reachable from an opted-in guest; this is connectivity for trusted images, not network isolation.
