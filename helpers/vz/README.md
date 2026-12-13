# nestlet-vz-helper

Helper process for the `vz` backend: one process per machine, running a Linux aarch64 guest on
Virtualization.framework. It is not part of the Cargo workspace.

It takes flags only (the runtime builds them in `crates/nestlet-vmm/src/vz/argv.rs`):

```text
--kernel <Image> --initramfs <file> --cmdline <string> --cpus <n> --memory-mib <n>
[--disk <path>[,ro]]... --control-socket <path>
```

Disks attach as virtio block devices in the order given. The guest's `nestlet.control` console
port is connected to the runtime's control socket, byte for byte. The boot console goes to
stderr. The helper exits 0 when the guest stops itself, 64 on a usage error and 1 on any other
failure, with a one-line `nestlet-vz-helper: <reason>` on stderr. Killing the process stops the VM.

## Build

On macOS 13 or later with Swift: `bash build.sh` builds and ad-hoc signs the helper with
`entitlements.plist` (`com.apple.security.virtualization`). Without the entitlement the framework
refuses to start and the helper reports that reason.

## Status

The flag parsing (`Sources/HelperOptions`) has unit tests that run anywhere Swift does
(`swift test`); they pass on Linux. The executable itself — the Virtualization.framework code in
`Sources/nestlet-vz-helper/main.swift` — has **not been compiled or run**: it needs macOS. Building,
signing, and booting the aarch64 fixture are task 7.1 of the `add-vz-linux-backend` change.
