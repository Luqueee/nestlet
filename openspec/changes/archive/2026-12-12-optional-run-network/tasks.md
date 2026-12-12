## 1. Opt-in foreground networking

- [x] 1.1 Add `run --network` to the CLI and the additive Attach wire option and acknowledgement. Route only opted-in attachments to QEMU user-mode networking with no forwarding. Test default-off, bare and explicit command forms, argv after the image, old-host detection and cleanup when network startup fails.
- [x] 1.2 Document the trusted-workload scope and non-firewall limitation. Extend the real QEMU/KVM CLI smoke with bounded DNS and outbound HTTP(S) checks against controlled endpoints, no forwarded endpoint, subsequent offline execution and release. Run the signed Debian `apt-get update` smoke if network access is available, `bash scripts/test-verify.sh`, `bash scripts/verify.sh local`, and strict OpenSpec validation. Report any untested guest or host behavior.

## Workflow follow-up

- Review before synchronizing or archiving the deltas. Update a local installation only when authorized and no workspace is active.
