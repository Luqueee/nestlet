# Linux aarch64 guest fixture

The guest for the `vz` backend: a Linux 6.12.63 arm64 kernel (`Image`), an initramfs with the
control `/init`, the `nestlet-agent` and the `/process` test executable, the static
`nestlet-oci-prepare` helper, a blank raw boot disk and a blank raw ext4 disk. `/init` is
`../control/init.c` and `/process` is `../control/process.c`, compiled for aarch64; nothing here
speaks to Virtualization.framework. The `/init`, the agent and the control protocol are the ones
the x86-64 control fixture uses, so a guest that boots here reaches the same readiness handshake.

It boots under Virtualization.framework on the one Mac it was tried on (Apple M5, macOS 27.2.1; see
the [runtime guide](../../../../../docs/runtime/README.md#vz-backend-linux-aarch64-guest-on-apple-silicon)):
the uncompressed `Image` is accepted, `hvc0` is the boot console and the agent finds
`nestlet.control`. Nothing is known about other macOS versions or machines. The boot check below
runs the same guest under QEMU's `virt` machine and TCG.

## Builder

Everything is built on a Linux x86-64 host with Docker, in an image built once with network
access and then used with `--network none`. `Dockerfile` fixes the Debian base image by digest, takes
the packages (`gcc-aarch64-linux-gnu`, `libc6-dev-arm64-cross`, kernel build dependencies, QEMU,
e2fsprogs, jq) from a dated `snapshot.debian.org` snapshot (2026-12-01), and installs Rust 1.99.1 with
its aarch64 standard library and protoc 36.2, each checked against a SHA-256. These pins select
bytes; they are not an audit of them, and availability of the snapshot and downloads is not
guaranteed. Building the image is not bit-reproducible, so the image ID is only recorded.

```sh
ROOT=$(pwd -P)                       # repository root
IN=/absolute/path/to/kernel-inputs   # linux-6.12.63.tar.xz, .tar.sign, trusted-kernel.gpg
WORK=$(mktemp -d)
IMG=nestlet-aarch64-builder:local
docker build -t "$IMG" crates/nestlet-runtime/tests/fixtures/aarch64
mkdir -p "$WORK"/{cargo,a,b}
# Fetch the locked Cargo dependencies once (the only step besides the image build that needs the network).
docker run --rm --user "$(id -u):$(id -g)" -v "$ROOT:/src:ro" -v "$WORK/cargo:/cargo" \
  -e HOME=/tmp -e CARGO_HOME=/cargo -w /src "$IMG" cargo fetch --locked --target aarch64-unknown-linux-gnu
for n in a b; do
  docker run --rm --network none --user "$(id -u):$(id -g)" -v "$ROOT:/src:ro" -v "$IN:/in:ro" \
    -v "$WORK/cargo:/cargo" -v "$WORK/$n:/out" -e HOME=/out -e CARGO_HOME=/cargo \
    -e NESTLET_BUILDER_IMAGE="$(docker image inspect "$IMG" --format '{{.Id}}')" -w /src "$IMG" \
    bash /src/crates/nestlet-runtime/tests/fixtures/aarch64/build.sh \
    /in/linux-6.12.63.tar.xz /in/linux-6.12.63.tar.sign /in/trusted-kernel.gpg /out/fixture
done
cmp "$WORK/a/fixture/SHA256SUMS" "$WORK/b/fixture/SHA256SUMS"
```

The kernel archive, signature and keyring are the manually obtained inputs described in the
[readiness fixture](../guest/README.md#inputs-and-host-prerequisites); `build.sh` checks the
archive's SHA-256 and the signing key's fingerprint, exactly as that fixture does, and downloads
nothing. The output directory holds `Image`, `kernel.config`, `initramfs.cpio.gz`, `base.raw`
(16 MiB of zeros), `blank.raw` (64 MiB, empty ext4 with a fixed UUID, hash seed and time),
`nestlet-oci-prepare`, `disk-probe` (a guest test program a macOS host cannot build), `root/` (the initramfs contents), `tool-versions.txt` and `SHA256SUMS`, plus
the kernel and Cargo build trees.

## Kernel

arm64 `defconfig` with `BLK_DEV_INITRD`, `DEVTMPFS`, `SYSFS`, `PCI`, `PCI_HOST_GENERIC`, `CONNECTOR`, `PROC_EVENTS`, `VIRTIO`,
`VIRTIO_PCI`, `VIRTIO_CONSOLE` and `VIRTIO_BLK` built in and modules disabled; the build fails if any
of them is not `=y`. It is a raw, uncompressed `Image`, the format that direct boot expects on
Apple Silicon (not yet confirmed there). Virtio-mmio stays as the defconfig has it.

## Recorded builds

Two builds on 2026-12-13 (the second set, after the kernel gained `CONNECTOR` and `PROC_EVENTS` and the agent changed) on Linux 7.3.8-1-cachyos x86-64, in an image built that day (GCC 12.2.0
and binutils 2.40 for aarch64, Rust 1.99.1, protoc 36.2, GNU cpio 2.13, gzip 1.12, mke2fs 1.47.0),
produced identical `SHA256SUMS`:

| Artifact | SHA-256 |
| --- | --- |
| `Image` | `a599c9a4c18654df1adf57191db7361794c303c2feb596711eeb5e1d673e7204` |
| `kernel.config` | `c52946e8629158b17985a1f80b56ff6d3f09c237efdca58d55618e75a329b096` |
| `base.raw` | `080acf35a507ac9849cfcba47dc2ad83e01b75663a516279c8b9d243b719643e` |
| `blank.raw` | `f10f0eafa74816d3806e5eea38b45228eb9589ef17b87fde9839ca8e8d59ae5c` |
| `root/init` | `54e5b78f0f7c0d3e721634e5e36a818cd43f9e345c8a9a29b519b2dae8107c0b` |
| `root/process` | `0ce835465c60293db77ad5d8e57a60130f027a860eaa99c1f5a93c82b93a8a4b` |
| `disk-probe` | `79fac8e43ba499673a4c0900184f609a5f41ef527ab771d9c9102116038081f8` |
| `root/agent` | `c84d183ea1615aec71677c8d196d9e6796a8b2c4a156db4d406317254617c18e` |
| `nestlet-oci-prepare` | `d95fd96c4fb851d4b01505eaa7392db2d8241160bb7140d79eafc8c907a0630c` |
| `initramfs.cpio.gz` | `c62a0876e20528e917546983985d9740b9b331d7424483c14ed4d88bad398159` |

The agent, the helper and so the initramfs follow the repository source at the commit that added
this fixture; they change legitimately when that source or `Cargo.lock` does, so recompute them
rather than treating them as pins. The kernel, disks, `init` and `process` depend only on the pinned
inputs and `../control/*.c`. This comparison does not show reproducibility on other hosts.

## Boot check

`check-boot.sh` boots the fixture under QEMU TCG on a `virt` machine (Cortex-A72, virtio-pci block
and serial devices, no KVM) and requires the exact readiness message `NESTLET_READY_V1\n` on the
`nestlet.control` port:

```sh
docker run --rm --network none --user "$(id -u):$(id -g)" -v "$ROOT:/src:ro" \
  -v "$WORK/a/fixture:/fx:ro" -e HOME=/tmp "$IMG" \
  bash /src/crates/nestlet-runtime/tests/fixtures/aarch64/check-boot.sh /fx
```

On 2026-12-13 it reported readiness in under two seconds, and an initramfs that is not a valid cpio
archive made it fail. This shows the kernel, `/init` and the agent work on emulated aarch64 with
virtio over PCI. It says nothing about Virtualization.framework, its devices, performance or the
`hvc0` console.
