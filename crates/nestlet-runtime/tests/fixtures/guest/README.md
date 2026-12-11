# Controlled guest fixture

This fixture boots Linux directly from a kernel and initramfs. `/init` mounts devtmpfs and sysfs, finds the virtio console port named `nestlet.control`, creates `/dev/virtio-ports/nestlet.control`, opens it and writes exactly `NESTLET_READY_V1\n` once. It then stays alive as PID 1 with the port descriptor open. This means only that this init service reached the write; it says nothing about applications, network, isolation or security. If the device never appears it waits indefinitely; the host must impose its own startup deadline. Failed mounts, opens or writes do not produce a successful readiness message. A disconnect partway through a write can leave a partial message; the service does not retry the message on a new connection.

## Inputs and host prerequisites

Use a Linux x86-64 build host with Bash, GNU coreutils, GNU tar, xz, GnuPG `gpgv`, GNU make, GCC with static libc headers and libraries, binutils, flex, bison, bc, OpenSSL and its development headers, GNU cpio, gzip and `qemu-img`. Linux kernel build dependencies for the chosen host distribution must also be installed; no root privileges or network are needed for the build. `qemu-system-x86_64` and KVM are only needed for a separate, explicitly enabled real-VM test.

Obtain these exact inputs **manually**, before running the build:

* [linux-6.12.63.tar.xz](https://cdn.kernel.org/pub/linux/kernel/v6.x/linux-6.12.63.tar.xz), SHA-256 `9502c5ffe4b894383c97abfccf74430a84732f04ee476b9c0d87635b29df7db3`, as listed in [kernel.org's signed checksums](https://cdn.kernel.org/pub/linux/kernel/v6.x/sha256sums.asc).
* [linux-6.12.63.tar.sign](https://cdn.kernel.org/pub/linux/kernel/v6.x/linux-6.12.63.tar.sign), the detached signature of the **uncompressed** tar archive.
* A local GnuPG keyring containing the release signing key with fingerprint `647F28654894E3BD457199BE38DBBDC86092693E`. Obtain and independently authenticate the key using [kernel.org's signature guidance](https://www.kernel.org/signature.html); do not treat an unverified keyserver download as authentication. Export the authenticated key to a dedicated binary keyring with `gpg --export 647F28654894E3BD457199BE38DBBDC86092693E > trusted-kernel.gpg`.

The build checks both the pinned compressed-archive SHA-256 and the detached signature, requiring that exact signing fingerprint. It does not retrieve any input. A missing key, invalid signature, changed archive or unavailable tool is a failure, not a skipped verification.

## Build

From this directory, passing absolute or relative local paths and an output path that **does not exist**:

```sh
bash build.sh /path/linux-6.12.63.tar.xz /path/linux-6.12.63.tar.sign \
  /path/trusted-kernel.gpg /path/new-fixture-output
```

The output contains `bzImage`, `initramfs.cpio.gz`, `base.qcow2` (a blank 16 MiB qcow2 disk), `kernel.config`, `tool-versions.txt` and `SHA256SUMS`, as well as the extracted kernel build tree and initramfs staging directory. Retain the checksums and tool versions alongside the three artifacts and check them before use with `(cd /path/new-fixture-output && sha256sum -c SHA256SUMS)`. A failed build can leave an incomplete output directory; remove it only after confirming its ownership, then choose a new output path or retry. The build does not overwrite an existing output directory.

The kernel source version and checksum are fixed, the resulting config is saved, and kernel build identity, timestamps, cpio ownership and gzip timestamp are fixed. The native compiler, static libc, linker, build tools and qemu-img are **not pinned**: `tool-versions.txt` records some versions, not the complete build environment. The generated checksums identify that build's artifacts; they are not independently published expected checksums or a claim that the output is trusted.

On 2026-12-11, two clean builds on Linux 7.3.8-1-cachyos x86-64 using GCC 16.2.1, GNU ld 2.47, make 4.4.1, cpio 2.15, gzip 1.15, qemu-img 11.1.4 and bc 1.08.2 produced identical SHA-256 values for all four outputs:

```text
08450c2a4dfd0fb752ad917b56d0c49b9a7f5b3ee92a614e5d3b824009cc4cba  bzImage
314c8dc8b0859fb6229394d0490a37b7a9d3849e63e0cacbc577a022ce824dcf  initramfs.cpio.gz
a868962514df6e6678042c72d4eebca7b842a2e4edd1df7e00bdf626a6fac15c  base.qcow2
e34d4f8caf40af2516c30fc96a0cf453530c8702f6453488dc58e846bc63b8f6  kernel.config
```

This comparison does not establish reproducibility on other hosts or toolchains.

## Runtime contract

Supply the generated kernel with QEMU `-kernel`, the initramfs with `-initrd`, and create a fresh writable qcow2 overlay backed by the caller's read-only `base.qcow2` for every instance. Attach the overlay as a virtio block device. The guest root is the initramfs, **not** the blank disk. Attach a `virtio-serial-pci` controller and a `virtserialport` named `nestlet.control` to that instance's private host chardev. Ensure the chardev connects before the host deadline and parse the exact newline-terminated message; merely connecting is not readiness. The lifecycle owns and removes the overlay and channel, never the base disk. This fixture provides no networking or guest command execution.

The opt-in smoke invocation and host evidence are documented in the [repository README](../../../../../README.md#qemu-lifecycle-smoke). It uses KVM and QEMU `-cpu host`: `/init` is linked against the build host's static libc, so the execution host must support its instructions. A fixture built on one host is not necessarily executable on another. Missing smoke prerequisites cause failure when explicitly invoked; the build itself launches no VM.

## Fast local check

```sh
cc -Wall -Wextra -Werror test_init.c -o /tmp/nestlet-test-init
/tmp/nestlet-test-init
```

This tests the exact bytes emitted by the write routine and an invalid file descriptor, using a local pipe; it does not boot Linux or test virtio. Use a private temporary directory instead of the example `/tmp` filename when multiple users share a host.
