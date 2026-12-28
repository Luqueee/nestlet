## Why

A project whose tests start containers cannot run them in an image machine. `dockerd` starts, but the guest kernel has no bridge, veth or netfilter, so Docker publishes no ports and creates no networks, and without overlayfs it copies every image layer. `docker exec` fails too: a process that joins the mount namespace of a machine process lands in the boot initramfs instead of the image.

## What Changes

- The x86-64 guest kernel gains what Docker Engine and its Swarm mode need: overlayfs, bridge, veth, VXLAN, netfilter with NAT, the cgroup v2 controllers and IPVS. The build fails when one is missing.
- The image is the root of a process's mount namespace, so `docker exec` and `nsenter` see it.

Nestlet does not install, start or configure Docker. The image brings it, and its root mounts `/sys`, cgroup v2 and a writable `/proc`.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `oci-workspaces`: the root of a process's mount namespace, and container engines inside an x86-64 image machine.

## Impact

`scripts/guest/container.ts` (kernel options), `nestlet-agent` (mounts) and `docs/runtime/README.md`. The x86-64 kernel grows from 13.5 to 14.7 MB. The agent is in the initramfs of both architectures, so both are repinned; users get the change with a new host release and a new SDK engine. The aarch64 kernel does not change.
