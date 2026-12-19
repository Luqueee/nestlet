#!/usr/bin/env bash
# Runs inside the pinned builder image (see build.ts): the kernel, the initramfs archive and the two qcow2
# disks. Mounts: /in (read-only: linux tarball, root/ staging tree), /out (the result).
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive LC_ALL=C TZ=UTC SOURCE_DATE_EPOCH=1765756800
export KBUILD_BUILD_TIMESTAMP='Mon Dec 15 00:00:00 UTC 2025'
export KBUILD_BUILD_USER=nestlet KBUILD_BUILD_HOST=fixture KBUILD_BUILD_VERSION=1
# Host tools of the kernel build and the disk tools; they shape no output bytes beyond their own formats.
apt-get update -qq >/dev/null
apt-get install -y -qq --no-install-recommends flex bison bc libelf-dev cpio qemu-utils >/dev/null

# Kernel: the readiness fixture recipe (tests/fixtures/guest/build.sh) with the same options.
src=/tmp/k
mkdir -p "$src"
tar -xJf /in/linux.tar.xz -C "$src"
k="$src/linux-$KERNEL_VERSION"
make -C "$k" -s x86_64_defconfig
"$k/scripts/config" --file "$k/.config" \
    -e BLK_DEV_INITRD -e DEVTMPFS -e SYSFS -e PCI -e VIRTIO -e VIRTIO_PCI \
    -e VIRTIO_CONSOLE -e VIRTIO_BLK -d MODULES -d DEBUG_INFO -d SYSTEM_TRUSTED_KEYS \
    --set-str SYSTEM_TRUSTED_KEYS '' --set-str SYSTEM_REVOCATION_KEYS ''
make -C "$k" -s olddefconfig
for option in BLK_DEV_INITRD DEVTMPFS SYSFS PCI VIRTIO VIRTIO_PCI VIRTIO_CONSOLE VIRTIO_BLK; do
    grep -qx "CONFIG_${option}=y" "$k/.config" || { echo "kernel option $option not enabled" >&2; exit 1; }
done
make -C "$k" -s -j"$(nproc)" bzImage
cp "$k/arch/x86/boot/bzImage" /out/kernel

# Initramfs: sorted newc archive, root-owned, fixed mtimes, no gzip timestamp.
cp -a /in/root /tmp/root
mkdir -p /tmp/root/dev /tmp/root/sys /tmp/root/etc
chmod 0755 /tmp/root /tmp/root/dev /tmp/root/sys /tmp/root/etc
find /tmp/root -exec touch -h -d "@$SOURCE_DATE_EPOCH" {} +
(cd /tmp/root && find . | sort | cpio --quiet --reproducible --owner=0:0 -o -H newc | gzip -n >/out/initramfs.cpio.gz)

# Disks: qcow2 v3 without lazy refcounts. The blank one holds an empty ext4 made with fixed ids and time.
qemu-img create -q -f qcow2 -o compat=1.1,lazy_refcounts=off /out/boot.qcow2 16M
uuid=6e657374-6c65-4000-8000-000000000001
truncate -s "${BLANK_MIB}M" /tmp/blank.raw
E2FSPROGS_FAKE_TIME=$SOURCE_DATE_EPOCH mke2fs -q -F -t ext4 -U "$uuid" \
    -E "hash_seed=$uuid,root_owner=0:0,lazy_itable_init=1,lazy_journal_init=1" /tmp/blank.raw
qemu-img convert -f raw -O qcow2 -o compat=1.1,lazy_refcounts=off /tmp/blank.raw /out/blank.qcow2

{
    echo "builder image: $BUILDER"
    gcc --version | head -n 1
    ld --version | head -n 1
    make --version | head -n 1
    cpio --version | head -n 1
    gzip --version | head -n 1
    qemu-img --version | head -n 1
    mke2fs -V 2>&1 | head -n 1
    cp "$k/.config" /out/kernel.config
} >/out/tool-versions.txt
chown -R "$HOST_UID:$HOST_GID" /out
