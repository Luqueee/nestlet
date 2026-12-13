#!/usr/bin/env bash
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
# The guest init is compiled here, not with the host toolchain: a host libc built for a newer CPU baseline once produced
# an init that panicked on CPUs without AVX-512. This is the image the control recipe pins; keep the two in step.
builder=catthehacker/ubuntu@sha256:a17ca1ab0676e450e5383024da90a53521edbbcf1e85b13a4d4a20bd5663eaa9
[ "$(uname -m)" = x86_64 ] || { echo 'x86_64 host required' >&2; exit 1; }
printf '%s  %s\n' 9502c5ffe4b894383c97abfccf74430a84732f04ee476b9c0d87635b29df7db3 "$archive" | sha256sum -c -
status=$(xz -dc -- "$archive" | gpgv --status-fd 1 --keyring "$keyring" "$signature" -)
printf '%s\n' "$status" | grep -Eq '^\[GNUPG:\] VALIDSIG 647F28654894E3BD457199BE38DBBDC86092693E '
mkdir -- "$out"
export LC_ALL=C TZ=UTC SOURCE_DATE_EPOCH=1765756800
export KBUILD_BUILD_TIMESTAMP='Mon Dec 15 00:00:00 UTC 2025'
export KBUILD_BUILD_USER=nestlet KBUILD_BUILD_HOST=fixture KBUILD_BUILD_VERSION=1

tar -xJf "$archive" -C "$out"
kernel="$out/linux-6.12.63"
make -C "$kernel" x86_64_defconfig
"$kernel/scripts/config" --file "$kernel/.config" \
    -e BLK_DEV_INITRD -e DEVTMPFS -e SYSFS -e PCI -e VIRTIO -e VIRTIO_PCI \
    -e VIRTIO_CONSOLE -e VIRTIO_BLK -d MODULES -d DEBUG_INFO -d SYSTEM_TRUSTED_KEYS \
    --set-str SYSTEM_TRUSTED_KEYS '' --set-str SYSTEM_REVOCATION_KEYS ''
make -C "$kernel" olddefconfig
for option in BLK_DEV_INITRD DEVTMPFS SYSFS PCI VIRTIO VIRTIO_PCI VIRTIO_CONSOLE VIRTIO_BLK; do
    grep -qx "CONFIG_${option}=y" "$kernel/.config" || { echo "kernel option $option not enabled" >&2; exit 1; }
done
make -C "$kernel" -j"$(nproc)" bzImage
cp "$kernel/arch/x86/boot/bzImage" "$out/bzImage"
cp "$kernel/.config" "$out/kernel.config"
mkdir -p "$out/root/dev" "$out/root/sys"
docker run --rm --network none -u "$(id -u):$(id -g)" -v "$here:/src:ro" -v "$out/root:/out" "$builder" \
    gcc -static -Os -Wall -Wextra -Werror -Wl,--build-id=none /src/init.c -o /out/init
touch -h -d "@$SOURCE_DATE_EPOCH" "$out/root" "$out/root/dev" "$out/root/sys" "$out/root/init"
(cd "$out/root" && printf '.\n./dev\n./sys\n./init\n' | cpio --quiet --reproducible --owner=0:0 -o -H newc | gzip -n > "$out/initramfs.cpio.gz")
qemu-img create -f qcow2 -o compat=1.1,lazy_refcounts=off "$out/base.qcow2" 16M
{
    echo "init builder image: $builder"
    docker run --rm --network none "$builder" sh -c 'gcc --version | head -n 1; ld --version | head -n 1; ldd --version | head -n 1'
    echo 'kernel build host toolchain:'
    gcc --version | head -n 1
    ld --version | head -n 1
    make --version | head -n 1
    cpio --version | head -n 1
    gzip --version | head -n 1
    qemu-img --version | head -n 1
} > "$out/tool-versions.txt"
(cd "$out" && sha256sum bzImage initramfs.cpio.gz base.qcow2 kernel.config > SHA256SUMS)
bash "$here/check-portable.sh" "$out"
echo "Fixture built in $out; retain SHA256SUMS and tool-versions.txt with it."
