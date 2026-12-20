#!/bin/sh
# Runs inside the pinned Alpine image (see build.sh): builds the static third-party programs of the
# engine from the pinned source archives into /out/bin, and copies the firmware into /out/firmware.
# /src holds the archives (downloaded and checked by build.sh), /scripts this directory.
set -eu
. /scripts/versions.env

apk add --no-cache bash coreutils build-base linux-headers python3 py3-setuptools meson ninja flex bison perl \
  pkgconf file glib-dev glib-static pcre2-dev zlib-dev zlib-static libffi-dev util-linux-dev \
  util-linux-static gettext-static ovmf >/dev/null

jobs=${ENGINE_JOBS:-4}
work=/work
mkdir -p "$work" /out/bin /out/firmware
export SOURCE_DATE_EPOCH=${SOURCE_DATE_EPOCH:-1767225600}

unpack() { # archive -> directory name
  tar -xf "/src/$1" -C "$work"
}

unpack "pcre2-$PCRE2_VERSION.tar.bz2"
(
  cd "$work/pcre2-$PCRE2_VERSION"
  ./configure --prefix=/usr/local --disable-shared --enable-static >/dev/null
  make -j"$jobs" install >/dev/null
)
export PKG_CONFIG_PATH=/usr/local/lib/pkgconfig LIBRARY_PATH=/usr/local/lib

# QEMU: x86-64 system emulator and tools, KVM only; the devices the host uses are all in the default
# x86 set (pc and q35, virtio-blk/net/serial, pflash, chardev sockets, stream and tap netdevs).
unpack "qemu-$QEMU_VERSION.tar.xz"
mkdir "$work/qemu-build"
(
  cd "$work/qemu-build"
  "$work/qemu-$QEMU_VERSION/configure" --static --target-list=x86_64-softmmu \
    --without-default-features --enable-system --enable-tools --enable-kvm --disable-tcg \
    --enable-strip --disable-fdt --disable-docs --disable-user --disable-guest-agent \
    --disable-werror --prefix=/usr
  make -j"$jobs" qemu-system-x86_64 qemu-img
)
cp "$work/qemu-build/qemu-system-x86_64" "$work/qemu-build/qemu-img" /out/bin/

# passt: a static build, as the host starts it as a child per NAT machine.
unpack "passt-$PASST_VERSION.tar.gz"
(
  cd "$work/passt-$PASST_VERSION"
  make -j"$jobs" passt CFLAGS="-O2 -static" LDFLAGS="-static"
)
cp "$work/passt-$PASST_VERSION/passt" /out/bin/

# e2fsprogs: only mke2fs and debugfs, which the image builder uses.
unpack "e2fsprogs-$E2FSPROGS_VERSION.tar.xz"
(
  cd "$work/e2fsprogs-$E2FSPROGS_VERSION"
  ./configure --disable-nls --disable-fuse2fs --disable-uuidd \
    --disable-defrag LDFLAGS=-static >/dev/null
  make -j"$jobs" >/dev/null
)
cp "$work/e2fsprogs-$E2FSPROGS_VERSION/misc/mke2fs" "$work/e2fsprogs-$E2FSPROGS_VERSION/debugfs/debugfs" /out/bin/

# QEMU finds its option ROMs in ../share/qemu of its own directory (it is relocatable): the BIOS of the
# default pc machine, the ROMs direct kernel boot and virtio-net use.
mkdir -p /out/share/qemu
for rom in bios-256k.bin kvmvapic.bin linuxboot_dma.bin efi-virtio.rom; do
  cp "$work/qemu-$QEMU_VERSION/pc-bios/$rom" "/out/share/qemu/$rom"
done

# OVMF: the edk2 build of Alpine's package at the date of the pinned image, recorded in SOURCES.txt.
for file in OVMF_CODE.fd OVMF_VARS.fd; do
  found=$(find /usr/share -name "$file" | head -n 1)
  [ -n "$found" ] || { echo "$file not found in the ovmf package" >&2; exit 1; }
  cp "$found" "/out/firmware/$file"
done
apk info -v ovmf > /out/ovmf.version

# Licence texts of what is redistributed, and the Alpine packages linked statically into QEMU,
# for the engine's NOTICE and SOURCES.txt (pack.ts assembles both).
mkdir -p /out/notice
cp "$work/qemu-$QEMU_VERSION/COPYING" /out/notice/qemu-COPYING
cp "$work/qemu-$QEMU_VERSION/COPYING.LIB" /out/notice/qemu-COPYING.LIB
cp "$work/qemu-$QEMU_VERSION/LICENSE" /out/notice/qemu-LICENSE
cp "$work/passt-$PASST_VERSION/LICENSES/GPL-2.0-or-later.txt" /out/notice/passt-GPL-2.0-or-later
cp "$work/passt-$PASST_VERSION/LICENSES/BSD-3-Clause.txt" /out/notice/passt-BSD-3-Clause
cp "$work/e2fsprogs-$E2FSPROGS_VERSION/NOTICE" /out/notice/e2fsprogs-NOTICE
cp "$work/pcre2-$PCRE2_VERSION/LICENCE.md" /out/notice/pcre2-LICENCE.md
pkgs="glib zlib util-linux-dev gettext-dev musl ovmf"
{
  echo "alpine $(cat /etc/alpine-release)"
  for package in $pkgs; do apk list -I "$package" | head -n 1; done
} > /out/packages.txt
for package in $pkgs; do
  echo "$package: $(apk info -a "$package" | sed -n '/license:/{n;p;}' | head -n 1)"
done > /out/package-licenses.txt
for package in $pkgs; do
  echo "$package: $(apk info -a "$package" | sed -n '/webpage:/{n;p;}' | head -n 1)"
done > /out/package-urls.txt

for file in /out/bin/*; do
  file "$file" | grep -Eq 'statically linked|static-pie linked' || { echo "$file is not static" >&2; exit 1; }
done
