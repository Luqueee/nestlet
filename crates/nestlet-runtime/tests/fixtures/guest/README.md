# Controlled guest fixture

This fixture boots Linux directly from a kernel and initramfs. `/init` mounts devtmpfs and sysfs, finds the virtio console port named `nestlet.control`, creates `/dev/virtio-ports/nestlet.control`, opens it and writes exactly `NESTLET_READY_V1\n` once. It then stays alive as PID 1 with the port descriptor open. This means only that this init service reached the write; it says nothing about applications, network, isolation or security. If the device never appears it waits indefinitely; the host must impose its own startup deadline. Failed mounts, opens or writes do not produce a successful readiness message. A disconnect partway through a write can leave a partial message; the service does not retry the message on a new connection.

## Inputs and host prerequisites

Use a Linux x86-64 build host with Bash, GNU coreutils, GNU tar, xz, GnuPG `gpgv`, GNU make, GCC, binutils, flex, bison, bc, OpenSSL and its development headers, GNU cpio, gzip, `qemu-img`, `qemu-system-x86_64` and Docker (or a compatible runtime). Linux kernel build dependencies for the chosen host distribution must also be installed; no root privileges are needed beyond what Docker requires. The guest `/init` is compiled inside the pinned builder image (the build runs it with `--network none`), so the first build needs that image, which Docker pulls if absent; the kernel is still compiled with the host toolchain. `qemu-system-x86_64` runs the portability check below under TCG; KVM is only needed for the separate, explicitly enabled real-VM test.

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

The kernel source version and checksum are fixed, the resulting config is saved, and kernel build identity, timestamps, cpio ownership and gzip timestamp are fixed. The guest `/init` is built by the compiler, linker and static libc of an image fixed by digest (`catthehacker/ubuntu@sha256:a17ca1ab…eaa9`, the same one the [control recipe](../control/README.md) pins; keep the two in step), so its bytes no longer depend on the host's libc. That image is third-party and the digest identifies its bytes, not an audit of them. The kernel's compiler, the linker, build tools, cpio, gzip and qemu-img are still the host's and are **not pinned**: `tool-versions.txt` records their versions and the builder digest, not the complete build environment. The generated checksums identify that build's artifacts; they are not independently published expected checksums or a claim that the output is trusted.

Before it finishes, the build runs `check-portable.sh`, which boots the result under QEMU TCG (no KVM) with the baseline `qemu64` CPU model and requires the exact readiness message. It exists because an earlier `/init`, linked against a build host's static libc, executed AVX-512 instructions unconditionally and panicked on a CPU without them. It shows that this guest reaches readiness on that CPU model; it does not show behaviour on other CPUs, machine types or accelerators.

On 2026-12-13, two clean builds on Linux 7.3.8-1-cachyos x86-64 using the pinned builder image (GCC 15.2.0, GNU ld 2.46, glibc 2.43), and on the host GCC 16.2.1, GNU ld 2.47, make 4.4.1, cpio 2.15, gzip 1.15, qemu-img 11.1.4 and bc 1.08.2, produced identical `SHA256SUMS`:

```text
08450c2a4dfd0fb752ad917b56d0c49b9a7f5b3ee92a614e5d3b824009cc4cba  bzImage
d60dde9756eb1168d8f9aeba6e317148fdffc0d26afafdd019a5415e6beb16ee  initramfs.cpio.gz
a868962514df6e6678042c72d4eebca7b842a2e4edd1df7e00bdf626a6fac15c  base.qcow2
e34d4f8caf40af2516c30fc96a0cf453530c8702f6453488dc58e846bc63b8f6  kernel.config
```

The kernel, disk and kernel config hashes are the ones the previous host-built fixture had; only the initramfs changed (it was `314c8dc8…` when `/init` was built with the host toolchain, and that one panics on CPUs without AVX-512). This comparison does not establish reproducibility on other hosts or toolchains.

## Runtime contract

Supply the generated kernel with QEMU `-kernel`, the initramfs with `-initrd`, and create a fresh writable qcow2 overlay backed by the caller's read-only `base.qcow2` for every instance. Attach the overlay as a virtio block device. The guest root is the initramfs, **not** the blank disk. Attach a `virtio-serial-pci` controller and a `virtserialport` named `nestlet.control` to that instance's private host chardev. Ensure the chardev connects before the host deadline and parse the exact newline-terminated message; merely connecting is not readiness. The lifecycle owns and removes the overlay and channel, never the base disk. This fixture provides no networking or guest command execution.

The opt-in smoke invocation and host evidence are documented in the [repository README](../../../../../README.md#qemu-lifecycle-smoke). It uses KVM and QEMU `-cpu host`. The build's portability check shows readiness on the `qemu64` model only, so a different CPU or accelerator is not covered by it. Missing smoke prerequisites cause failure when explicitly invoked. The build launches one short TCG guest for the portability check and no other VM.

## Fast local check

```sh
cc -Wall -Wextra -Werror test_init.c -o /tmp/nestlet-test-init
/tmp/nestlet-test-init
```

This tests the exact bytes emitted by the write routine and an invalid file descriptor, using a local pipe; it does not boot Linux or test virtio. Use a private temporary directory instead of the example `/tmp` filename when multiple users share a host.
