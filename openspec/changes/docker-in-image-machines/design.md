## Context

`scripts/guest/container.ts` builds the kernel from `x86_64_defconfig` plus a list of options, without modules. The agent mounts the image under a directory of the boot root, gives it `/dev` and `/proc` in a private mount namespace, and enters it with `chroot`. `setns` resets a process's root to the root of the namespace, which was still the initramfs.

## Goals / Non-Goals

**Goals:** an unmodified Docker Engine with overlay2, published ports, user networks, resource limits and Swarm in an x86-64 image machine.
**Non-Goals:** shipping or starting Docker, a writable `/proc` or `/sys` by default, aarch64, macOS guests, publishing a container's port on the host, a boundary inside the machine.

## Decisions

- **One kernel for every machine.** Rejected for now: a second kernel chosen per machine, which doubles the assets and their pins and needs an API field. See the first risk.
- **Built in, not modules.** The kernel has `MODULES` off, and an image has no modules for it.
- **The full list is in the recipe**, also the options that `x86_64_defconfig` sets, so a kernel update cannot drop one without failing the build. The list follows moby's `contrib/check-config.sh`.
- **Move the image's mount over `/` before `chroot`.** Rejected: `pivot_root`, which refuses the initramfs as the old root.

## Risks / Trade-offs

- More kernel code is reachable by image root in every x86-64 machine, also in those that never run containers. The boundary is still the virtual machine. If Nestlet is to run hostile workloads, a separate kernel is the alternative.
- Each command has its own mounts, so a second `exec` does not see the `/sys` and `/proc` that the one running `dockerd` mounted → documented.
