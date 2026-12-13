#!/usr/bin/env bash
# Build the Linux aarch64 guest fixture inside the builder image (see README.md).
# Run it as: bash build.sh linux-6.12.63.tar.xz linux-6.12.63.tar.sign trusted-kernel.gpg new-output-directory
# with the repository at /src (read-only), Cargo's home at /cargo (dependencies already
# fetched), and the output directory under /out. Nothing is downloaded.
set -euo pipefail

if [ "$#" -ne 4 ]; then
    echo "usage: bash build.sh linux-6.12.63.tar.xz linux-6.12.63.tar.sign trusted-keyring.gpg new-output-directory" >&2
    exit 2
fi
archive=$(realpath "$1")
signature=$(realpath "$2")
keyring=$(realpath "$3")
out=$(realpath -m "$4")
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
fixtures=$(dirname -- "$here")
root=${NESTLET_SOURCE:-/src}
for tool in aarch64-linux-gnu-gcc cargo gpgv make cpio mke2fs; do
    command -v "$tool" >/dev/null || { echo "$tool is required (run this script in the builder image)" >&2; exit 1; }
done
[ "$(uname -m)" = x86_64 ] || { echo 'x86_64 build host required' >&2; exit 1; }

# Same kernel release, tarball and signing key as the x86-64 readiness fixture.
printf '%s  %s\n' 9502c5ffe4b894383c97abfccf74430a84732f04ee476b9c0d87635b29df7db3 "$archive" | sha256sum -c -
status=$(xz -dc -- "$archive" | gpgv --status-fd 1 --keyring "$keyring" "$signature" -)
printf '%s\n' "$status" | grep -Eq '^\[GNUPG:\] VALIDSIG 647F28654894E3BD457199BE38DBBDC86092693E '
mkdir -- "$out"
export LC_ALL=C TZ=UTC SOURCE_DATE_EPOCH=1765756800
export KBUILD_BUILD_TIMESTAMP='Mon Dec 15 00:00:00 UTC 2025'
export KBUILD_BUILD_USER=nestlet KBUILD_BUILD_HOST=fixture KBUILD_BUILD_VERSION=1

# Kernel: arm64 defconfig with the guest's devices built in. Direct boot needs an
# uncompressed `Image`; virtio over PCI and the generic PCI host are what a
# virtualized arm64 machine exposes, virtio-mmio stays as defconfig has it.
tar -xJf "$archive" -C "$out"
kernel="$out/linux-6.12.63"
kmake() { make -C "$kernel" ARCH=arm64 CROSS_COMPILE=aarch64-linux-gnu- "$@"; }
kmake defconfig
"$kernel/scripts/config" --file "$kernel/.config" \
    -e BLK_DEV_INITRD -e DEVTMPFS -e SYSFS -e PCI -e PCI_HOST_GENERIC -e VIRTIO -e VIRTIO_PCI \
    -e VIRTIO_CONSOLE -e VIRTIO_BLK -e CONNECTOR -e PROC_EVENTS -d MODULES -d DEBUG_INFO -d SYSTEM_TRUSTED_KEYS \
    --set-str SYSTEM_TRUSTED_KEYS '' --set-str SYSTEM_REVOCATION_KEYS ''
kmake olddefconfig
for option in BLK_DEV_INITRD DEVTMPFS SYSFS PCI PCI_HOST_GENERIC VIRTIO VIRTIO_PCI VIRTIO_CONSOLE VIRTIO_BLK CONNECTOR PROC_EVENTS; do
    grep -qx "CONFIG_${option}=y" "$kernel/.config" || { echo "kernel option $option not enabled" >&2; exit 1; }
done
kmake -j"$(nproc)" Image
cp "$kernel/arch/arm64/boot/Image" "$out/Image"
cp "$kernel/.config" "$out/kernel.config"

# Guest programs. Paths inside the container are fixed so they do not enter the binaries.
export CARGO_HOME=${CARGO_HOME:-/cargo} CARGO_TARGET_DIR="$out/target"
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc
export CC_aarch64_unknown_linux_gnu=aarch64-linux-gnu-gcc
export RUSTFLAGS='-C target-feature=+crt-static'
(cd "$root" && cargo build --locked --offline --release --target aarch64-unknown-linux-gnu \
    -p nestlet-agent -p nestlet-images --bin nestlet-agent --bin nestlet-oci-prepare)
release="$out/target/aarch64-unknown-linux-gnu/release"
mkdir -p "$out/root/dev" "$out/root/sys" "$out/root/etc"
cp -- "$release/nestlet-agent" "$out/root/agent"
cp -- "$release/nestlet-oci-prepare" "$out/nestlet-oci-prepare"
for program in init process; do
    aarch64-linux-gnu-gcc -static -Os -Wall -Wextra -Werror -Wl,--build-id=none \
        "$fixtures/control/$program.c" -o "$out/root/$program"
done
# Guest test program built here because a macOS test host cannot build Linux programs.
aarch64-linux-gnu-gcc -static -Os -Wall -Wextra -Werror -Wl,--build-id=none \
    "$fixtures/control/disk-probe.c" -o "$out/disk-probe"
chmod 0755 "$out/root/init" "$out/root/agent" "$out/root/process"
touch -h -d "@$SOURCE_DATE_EPOCH" "$out/root" "$out/root/dev" "$out/root/sys" "$out/root/etc" \
    "$out/root/init" "$out/root/agent" "$out/root/process"
(cd "$out/root" && printf '.\n./dev\n./sys\n./etc\n./init\n./agent\n./process\n' \
    | cpio --quiet --reproducible --owner=0:0 -o -H newc | gzip -n > "$out/initramfs.cpio.gz")

# Disks. `base.raw` is the blank boot disk; `blank.raw` is a standalone image holding an
# empty ext4 filesystem with fixed identifiers and time.
truncate -s 16M "$out/base.raw"
truncate -s 64M "$out/blank.raw"
E2FSPROGS_FAKE_TIME=$SOURCE_DATE_EPOCH mke2fs -q -F -t ext4 -L nestlet-blank \
    -U 6d0fd4a5-1f0a-4c3e-9d5c-7a1b2c3d4e5f \
    -E hash_seed=0f1e2d3c-4b5a-4968-8776-655443322110,lazy_itable_init=0,lazy_journal_init=0,root_owner=0:0 \
    "$out/blank.raw"

{
    echo "builder image: ${NESTLET_BUILDER_IMAGE:-unrecorded}"
    echo 'toolchain:'
    aarch64-linux-gnu-gcc --version | head -n 1
    aarch64-linux-gnu-ld --version | head -n 1
    cargo --version
    rustc --version
    "$PROTOC" --version
    make --version | head -n 1
    cpio --version | head -n 1
    gzip --version | head -n 1
    mke2fs -V 2>&1 | head -n 1
} > "$out/tool-versions.txt"
(cd "$out" && sha256sum Image initramfs.cpio.gz base.raw blank.raw nestlet-oci-prepare disk-probe root/agent root/init root/process kernel.config > SHA256SUMS)
echo "Fixture built in $out; retain SHA256SUMS and tool-versions.txt with it."
