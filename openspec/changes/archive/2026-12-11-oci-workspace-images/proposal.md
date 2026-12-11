# Proposal

## Why

Nestlet can boot a controlled guest and run explicit processes, but it cannot yet use an OCI filesystem as a workspace. A reproducible local-image slice will establish that integration without confusing an application image with a bootable guest or claiming container or security support.

## What Changes

- Prepare a workspace filesystem from a self-contained local OCI image layout selected for guest Linux/amd64, keeping the controlled Linux boot guest and Nestlet agent separate from the image rootfs.
- Accept omitted index platforms using verified image configuration, guest-rooted absolute symlink targets and sticky/setgid directories. Strip set-id from regular files and mount workspace filesystems with `nosuid,nodev`.
- Provide guest loopback and private minimal Linux device and process views for workspace executions without requiring image setup commands.
- Verify image content and apply layers, including whiteouts, into an immutable shared cache; create independent writable instance resources and clean up only their owner’s resources. Concurrent preparation must not overwrite verified entries; automatic cache eviction is deferred by default.
- Make an explicit workspace command execute against the prepared filesystem through the existing guest control and process lifecycle, using OCI environment, working directory and user defaults unless explicitly overridden, with observable output and optional existing networking. For networked workspaces, install a DNS fallback only when the image has no resolver entry, without changing shared image content. Preparing a workspace does not automatically run OCI ENTRYPOINT or CMD.
- Bound untrusted image processing with documented defaults and limits configurable programmatically by the consumer; their values remain undecided.
- Verify the slice offline with a reproducible two-layer fixture and real guests, including failures, reuse, isolation and cleanup. Partial comparative and integration investigations exist; further evaluation is required before selecting implementation technologies.
- Defer registry references, tags, private registry authentication and OCI service-mode defaults/overrides to future work; an arbitrary explicit workspace process is not that service mode.

## Capabilities

### New Capabilities

- `oci-workspaces`: Local OCI layout preparation, image verification and shared caching, independent workspace instances, explicit guest execution and evidence of the resulting behavior.

### Modified Capabilities

None. Existing lifecycle, guest process and networking requirements continue to apply without changing their contracts.

## Impact

The runtime, controlled guest, agent and possibly versioned control protocol will require an evidence-based integration decision. Fixture construction and real-QEMU tests must exercise the complete path; dependencies and tools are undecided. The scope excludes a public SDK, Docker socket or Compose integration, multi-OS support, registry access and any claim that a VM security boundary has been established or approved.
