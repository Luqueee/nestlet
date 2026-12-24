# nestlet-vz-helper

Helper process for the `vz` backend: one process per machine, running a Linux aarch64 or a macOS
aarch64 guest on Virtualization.framework. It is not part of the Cargo workspace.

It takes flags only (the runtime builds them in `crates/nestlet-vmm/src/vz/argv.rs`). A Linux guest:

```text
--kernel <Image> --initramfs <file> --cmdline <string> --cpus <n> --memory-mib <n>
[--disk <path>[,ro]]... (--control-socket <path> | --control-fd <n>)
[--network-fd <n> --network-mac <address>]
```

A macOS guest (`--boot macos`; the Linux flags are refused, and these flags are refused without it):

```text
--boot macos --hardware-model <file> --auxiliary-storage <file> --machine-identifier <file>
--vsock-port <n> --cpus <n> --memory-mib <n> [--disk <path>[,ro]]... --control-socket <path>
```

Disks attach as virtio block devices in the order given (for macOS the first is the system disk).
A Linux guest's `nestlet.control` console port is connected to the runtime's control socket, byte
for byte, and its boot console goes to stderr. `--control-fd` is that socket already connected and
inherited, for a path too long to connect to. `--network-fd` is an inherited datagram socket that
carries one Ethernet frame per message; the other end is `nestlet-net`. A macOS guest has a virtio socket device instead:
the helper connects to the control socket first, then passes the first connection the guest agent
opens to `--vsock-port` to it, byte for byte (a second guest connection is refused). The macOS
machine has no graphics, window, network, audio or shared-directory device. If
`--machine-identifier` does not exist the helper generates a fresh identifier and writes it there
(mode 0600), which makes the instance a distinct machine; an existing file is read, so a restart
keeps the machine. The helper exits 0 when the guest stops itself, 64 on a usage error and 1 on
any other failure (including the framework refusing to start another macOS guest), with a one-line
`nestlet-vz-helper: <reason>` on stderr. Killing the process stops the VM. The helper also exits
when the process that started it is gone, which stops the VM too.

```text
nestlet-vz-helper install --restore-image <file.ipsw> --output <new directory>
                          [--cpus <n>] [--memory-mib <n>] [--disk-gib <n, default 64>]
```

`install` creates a macOS bundle's `disk.img` (sparse raw), `auxiliary.bin` and
`hardware-model.bin` from a local restore image you supply, printing `installing: N%` lines on
stderr. The output directory must not exist and is removed if the installation fails (not if the
process is killed). It writes no manifest and keeps no machine identifier. Framework calls run on
the main queue; calling them elsewhere trapped the process.

## Build

On macOS 13 or later with Swift: `bash build.sh` builds and ad-hoc signs the helper with
`entitlements.plist` (`com.apple.security.virtualization`). Without the entitlement the framework
refuses to start and the helper reports that reason.

## Status

Built, signed and run on one Mac (Apple M5, macOS 27.2.1, Swift 6.4.2 and 6.4.4): it boots the aarch64
fixture to readiness and passes the VZ conformance cases listed in the
[runtime guide](../../docs/runtime/README.md#vz-backend-linux-aarch64-guest-on-apple-silicon).
Nothing is known about other macOS versions or machines. The flag parsing
(`Sources/HelperOptions`) has unit tests (`swift test`) that pass on macOS and on Linux.

The Linux machine has the boot console, the named control port, the disks, an entropy device (the
guest agent needs an initialized random pool) and, with `--network-fd`, a network device; no
graphics, audio or shared directory.

The macOS mode and `install` were run on the same Mac (Apple M5, macOS 27.2.1, Swift 6.4.2) with a
macOS 27.2.1 (26B131) guest, by hand: `install` produced a bundle that booted; a guest whose
LaunchDaemon connects to the vsock port reached a stand-in control socket, got a reply back and shut
itself down, and the helper exited 0; a disk first booted under another machine identifier booted
under a fresh one; a missing control socket exits 1 naming it; two helpers ran at once and a third
was refused by the framework with exit 1; killing the helpers left none running. Not run: a second
guest connection, anything with the Darwin agent or the runtime, other macOS versions.
