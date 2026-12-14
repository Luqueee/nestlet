# Proposal

## Why

Today a TypeScript caller acquires a renewable workspace lease against an image ID configured by the host. A developer who wants ten identical workers must prepare a local OCI layout elsewhere, configure the host and handle lifecycle details. Make the reusable artifact, the running machine and its durable data separate resources. In particular, installing packages once should not require keeping the original VM alive.

A second use case needs real servers rather than OCI process roots: boot a prepared Linux system disk with its own kernel and systemd, then repeat runs from sealed disk generations. Resuming live processes or forwarding host ports would change the experiment.
## What Changes

- Offer `Machine`, `Image`, `SystemDisk`, `Network`, `Volume` and `Snapshot` from a proposed `nestlet` TypeScript entry point. Keep the existing experimental client and v1 wire semantics intact. Make quick start and fluent builders use the same validated plan.
- Add an independent system disk path: Linux disk boot with systemd, direct access over an approved private bridge, sealed QCOW2 generations and clean cold starts.
- Build layered OCI images from TypeScript or Dockerfiles, import, pull, inspect, export and manage them locally, and commit a machine's filesystem without its RAM or mounted data.
- Run commands, transfer files, attach persistent volumes and choose no network, NAT or a host-approved LAN bridge with DHCP or static IPv4. Report actual configuration.
- Accept resource objects or scoped identifiers in the SDK. Machine names are optional; every machine has a unique ID.
- Create independent cold-booted machines with `Machine.fork(vmOrNameOrId, options?)` without publishing an intermediate image. Reserve `Machine.restore(snapshot)` for disk and RAM recovery; never silently substitute a cold boot on restore.
- Add versioned host operations and capability negotiation. Deliver in independently verifiable stages; this is a proposal, not a declaration of support.

## Capabilities

### New Capabilities

- `system-disks`: full-system machines, sealed disk generations and clean cold starts.
- `machine-images`: OCI catalog, builds, caching and filesystem commits.
- `machine-volumes`: durable data and exclusive mount ownership.
- `machine-checkpoints`: coordinated memory restores and independent disk-only forks.

### Modified Capabilities

- `typescript-workspace-client`: resource API and scoped lifecycle alongside leases.
- `host-workspace-api`: versioned resource operations, ownership and compatibility.
- `guest-networking`: explicit bridge attachment to an existing DHCP network.
- `vm-backends`: distinguish Linux system disk boot from direct kernel and macOS boot.

## Impact

Touches `packages/client`, host and guest protocols, runtime, image preparation, guest agent, backend capability checks and conformance fixtures. Registry access, a build engine, persistent storage, privileged network setup and memory snapshots introduce distinct trust boundaries. No registry publication, automatic host network reconfiguration, cloud service, new platform guarantee or change to offline workspace defaults. Review scenarios and dependency choices before implementation.
