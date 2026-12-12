## Context

Foreground Attach currently passes `StartOptions { network: None, proxy: None }`; it does not inherit the forwarding configuration of unary Start. QEMU user-mode networking and workspace DNS initialization already exist. The supported Linux control fixture configures `eth0`, the QEMU gateway, and the resolver when a NIC is present.

## Decisions

- Parse `--network` with the run options, before the image or `--` separator. A bare network opt-in still uses the configured default shell with `-it`; tokens after an explicit image remain guest arguments. No implicit networking or persistent image setting.
- Append a boolean to `AttachStart` defaulting to false and acknowledge the selected mode on the Started event with an additive field. The CLI rejects an absent acknowledgement on an opted-in run; an older host can have started the workspace offline, so use the existing bounded release path. Do not retry Start or rewrite unary request semantics.
- For an opted-in run, reuse `NetworkConfig` with an empty forwarding list and `proxy: None`. Rely on current readiness and resolver initialization and a network-configured guest. No port binding, firewall manipulation or environment proxy injection. Document that QEMU user-mode networking can reach host services or the LAN and does not limit egress to the internet.

## Verification

Use the existing QEMU/KVM fixture with a controlled DNS and HTTP(S) target to exercise non-loopback guest networking through QEMU user mode, keeping certificate validation and bounded timeouts. Verify that nobody publishes a forwarding listener and a subsequent run remains offline. In a separate opt-in smoke, start Debian with `nestlet run --network` and exercise `apt-get update` on the signed configured repositories when network access is available.

## Rollout

Update CLI and shared host together; keep mismatched-host detection. The installed host should only be restarted when its active inventory is empty. Installing a verified release binary and restarting the host are separate from implementing the code. No package publication or tag change.
