# Proposal

## Why

The real-host conformance suite is the evidence that both SDKs work against a real `nestlet-host` with QEMU/KVM guests, and it is slow: 49 scenarios, about 10 s each, 8 to 9 minutes with one runner per SDK. Splitting it into shards inside private sandboxes (`scripts/real-sandbox.sh`, `scripts/real-conformance.sh`) brought it to about 4 minutes on one machine, close to what one machine's 16 threads allow. The next gain is more machines: a second node (`px`, a Proxmox host with KVM, 12 threads, 8 GB it can lend) roughly adds a third of the capacity. Today the machinery is two shell scripts with the lab layout and the shard count baked in, no scheduling (a modulo split), and no way to run on another host.

## What Changes

- Add a Rust crate `nestlet-rig` (library plus one binary, not published) that runs the real-host conformance scenarios of both SDKs across a set of nodes: the local machine and any machine reachable over SSH.
- Nodes are configured only through environment variables, with nothing about any machine in the repository.
- Work is one scenario of one SDK per unit, taken from a shared queue by whichever node has capacity, largest expected duration first.
- Each unit runs in a private user, PID and mount namespace with an overlay of the node's lab store, implemented in Rust (what `real-sandbox.sh` does today).
- Remote nodes are driven by a small agent started over SSH that speaks JSON lines on stdin/stdout: no daemon, no listening port.
- Reports are merged into the same per-SDK report format the runners write today, with a table and an exit status.
- Once the rig reproduces a run and is faster, `scripts/real-sandbox.sh` and `scripts/real-conformance.sh` are removed.

Out of scope: running the TypeScript runner on `px` in the first version (no Node there), CI integration (the existing `real-vm` workflow is separate and untouched), and any change to the wire, the host or the SDKs.

## Capabilities

### New Capabilities
- `test-rig`: how real-host conformance is distributed over nodes, configured, isolated, scheduled and reported.

### Modified Capabilities
- None.
