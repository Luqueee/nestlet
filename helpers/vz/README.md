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

Built, signed and run on one Mac (Apple M5, macOS 27.2.1, Swift 6.4.2): it boots the aarch64
fixture to readiness and passes the VZ conformance cases listed in the
[runtime guide](../../docs/runtime/README.md#vz-backend-linux-aarch64-guest-on-apple-silicon).
Nothing is known about other macOS versions or machines. The flag parsing
(`Sources/HelperOptions`) has unit tests (`swift test`) that pass on macOS and on Linux.

The machine has the boot console, the named control port, the disks and an entropy device (the
guest agent needs an initialized random pool); no network, graphics, audio or shared directory.
