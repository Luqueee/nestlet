# Proposal

## Why

Nestlet only runs on Linux x86-64. A developer on a Mac or on Windows cannot run `nestlet run`, and the only answer today is a Linux VM or WSL2. Both systems have a hypervisor of their own that Nestlet can use directly.

## What Changes

- **Nestlet on Apple Silicon Macs**, on Apple's Virtualization.framework. The `vz` backend already boots a guest there; this change makes a host serve machines with it.
- **Nestlet on Windows 11 x86-64**, on QEMU with the Windows Hypervisor Platform. It does not use WSL2.
- **The same first set of features on both:** `run`, `exec`, terminals, `ps`, `start`, `stop` and `rm` on image machines, machines that survive a host restart, networking with `--network`, and the loopback forward that the SDKs offer. Windows also gets disk snapshots and `fork`.
- **A network helper**, `nestlet-net`, for the two systems, where `passt` does not exist. Like `passt` today, it keeps machines away from services that listen only on the user's `localhost`.
- **One download per system** with everything the host needs, and one command, `nestlet daemon install`, that starts it for the current user and at login.
- **CI compiles and tests the workspace on macOS and Windows**, so a Linux change cannot break them unnoticed, as already happened with macOS.

Linux keeps its behavior, its files and `passt`.

**Not included in this first version:**

- Shared directories (`--volume`, `nestlet volume`) on either system.
- Memory snapshots on either system, and disk snapshots on macOS.
- System disks, `build`, bridges, and a host shared by several users.
- The embedded engine of the SDKs. On macOS the three SDKs use the installed host through its socket. On Windows only the TypeScript SDK does.
- `nestlet update`: running the installer again updates these systems.
- Intel Macs, Windows on ARM, x86-64 images on a Mac, a Homebrew or winget package, and paid code signing certificates.

A request for any of these fails with a message that names what is missing. Nothing is silently replaced.

## Capabilities

### New Capabilities

- `macos-host`: what a macOS host serves, where it lives, how it starts and stops, and what it refuses.
- `windows-host`: the same for Windows, with its hypervisor, its private endpoint and its process cleanup.

### Modified Capabilities

- `vz-backend`: the Linux guest gets a network device and forwards, and its VM ends with the host.
- `vm-backends`: the default backend on macOS and Windows.
- `guest-networking`: NAT and its loopback isolation no longer depend on `passt` alone.
- `host-installation`: archives and installers for the two systems.
- `host-socket-access`: the endpoint of a Windows host.
- `daemon-cli`: outside Linux there is only a host for the current user.
- `repository-verification`: checks on macOS and Windows.

## Impact

- `crates/nestlet-vmm`, `crates/nestlet-runtime` and `crates/nestlet-images`: about 400 uses of Unix interfaces need a Windows counterpart; another 300 or so belong to Linux-only modules and are left out of the other builds.
- `helpers/vz` (Swift) gets a network option. `helpers/net` is new, in Go, on `gvisor-tap-vsock` (Apache 2.0).
- `scripts/guest` builds an ARM64 guest. `scripts/engine` builds QEMU and `mke2fs` for Windows, and `mke2fs` for macOS.
- `install/install.sh`, a new `install/install.ps1`, and the release and verification workflows.
- `docs/runtime/README.md`, `docs/development/README.md`, `README.md` and the installation pages of the site.
- No change to the gRPC API.
- Real guests on macOS need a physical Mac. For Windows, GitHub's runners install the hypervisor feature; the first task checks whether guests boot there.
