# Design

## Context

`nestlet-host` resolves programs through `tool(name, given)` in `host.rs` (an explicit path from `host.json`, else `PATH` plus `/usr/sbin` and `/sbin` for e2fsprogs tools and passt), the firmware through candidate paths in `install.rs`, and the guest assets in `$XDG_DATA_HOME/nestlet/guest/<version>/` (`install::guest_dir`). The SDKs start a private host with `--managed` and refuse to download anything (`typescript-workspace-client`, "Zero-argument client resolution"). Sizes today: host 17 MB, guest assets 16 MB, OVMF code 3.5 MB, QEMU system binary 28 MB (dynamic, 64 libraries) [measured on the build machine].

## Decisions

- **One engine directory, one lookup rule.** Layout:
  ```
  bin/       nestlet-host qemu-system-x86_64 qemu-img passt mkfs.ext4 debugfs
  firmware/  OVMF_CODE.fd OVMF_VARS.fd
  share/qemu/ bios-256k.bin kvmvapic.bin linuxboot_dma.bin efi-virtio.rom   (QEMU finds them next to bin/)
  guest/     kernel initramfs.cpio.gz boot.qcow2 blank.qcow2 SHA256SUMS
  NOTICE     SOURCES.txt
  ```
  `--engine DIR` (or `NESTLET_ENGINE`) makes `tool`, the firmware lookup and `guest_dir` try `DIR` first. An explicit `host.json` path still beats it, and `mkfs.ext4` is a regular-file copy of `mke2fs` (it picks the file system from its name, and a package cannot carry links). The flag is part of the host, not the SDK: the SDK stays free of policy.
- **The guest assets in the engine are checked like installed ones**, against the SHA-256 digests compiled into the host, so a tampered or mismatched engine fails at start, not at run time.
- **Search order in the SDK:** explicit `socketPath`, the standard socket, `nestlet-host` on `PATH` (the user's own install is never shadowed), the engine, then the `nestlet setup` error. An engine never starts a host the user did not ask for: it is the private, managed host of the client that found it, as today.
- **TypeScript: an optional npm dependency.** `@nestlet/engine-linux-x64` with `os`/`cpu` filters and an exact version, resolved with `require.resolve`. No network at run time and it works with an offline cache. The package only contains the engine files; it has no scripts.
- **Go: download on first use.** A Go module cannot carry about 50 MB without making every `go get` pay for it. The SDK downloads the release file, compares its SHA-256 with the digest in the SDK source **before** extracting, extracts into a `0700` directory next to the cache and renames it atomically, and never executes anything from a partial download. A second process that finds the directory present uses it. The download URL and digest are constants of the SDK release.
- **Static QEMU is the risk.** QEMU is built against musl in an Alpine container with only `x86_64-softmmu`, KVM, q35, virtio, no GUI, audio, USB or network backends other than user and tap. The option ROMs the default pc machine, direct kernel boot and virtio-net load are shipped in `share/qemu/`, where a relocatable QEMU finds them next to `bin/`. If the build does not work statically, the fallback is the dynamic binaries plus the needed libraries in `lib/` run through the bundled loader; that is larger and is decided in the first task.
- **License and sources.** QEMU (GPL-2.0-or-later), passt (GPL-2.0-or-later, BSD-3-Clause), e2fsprogs (GPL-2.0, LGPL, MIT) and OVMF (BSD-2-Clause-Patent) are redistributed. Each release carries `NOTICE` and `SOURCES.txt` (upstream tarball URL, version and SHA-256, plus the build patches), and the GitHub release holds those source tarballs. The owner must approve this before the first publication.
- **One version number.** The engine is built from the same tag as the host. The SDK pins it: TS in `package.json`, Go in a constant that `release:prepare sdk` updates. A new SDK release never points at an engine that is not published.

## Risks

- A static QEMU may not build or may differ in behavior from the distribution's (migration of saved state is irrelevant, but snapshots/`savevm` must still work; the real suite covers it).
- The engine is large per platform; `npm install` pays about its size once per project. Measure before publishing, and tell the user.
- A Go download needs network once; offline, the error names the engine and the manual alternative (`install.sh` then `nestlet setup`).
- `/dev/kvm` remains a prerequisite; the typed setup error must say so first.
- Two engines of different versions can coexist in the cache; removal is manual.

## Out of scope

The CLI and `nestlet setup` do not use the engine; the CLI's installer is unchanged. Other platforms (arm64, macOS) and a bridge network need more than a bundle and stay as they are. Updating the engine independently of the host is not supported.
