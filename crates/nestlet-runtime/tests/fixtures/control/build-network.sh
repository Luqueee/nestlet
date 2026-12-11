#!/usr/bin/env bash
set -euo pipefail
if [ "$#" -ne 3 ]; then
    echo 'usage: bash build-network.sh control-fixture network-helper new-output-directory' >&2
    exit 2
fi
base=$(realpath "$1")
helper=$(realpath "$2")
out=$(realpath -m "$3")
(cd "$base" && sha256sum -c SHA256SUMS)
mkdir -- "$out"
export LC_ALL=C TZ=UTC SOURCE_DATE_EPOCH=1765756800
mkdir -p "$out/root/dev" "$out/root/sys" "$out/root/etc"
cp -- "$base/bzImage" "$base/base.qcow2" "$out/"
(cd "$out/root" && gzip -dc "$base/initramfs.cpio.gz" | cpio --quiet -i --no-absolute-filenames init agent process ./init ./agent ./process)
[ -f "$out/root/init" ] && [ -f "$out/root/agent" ] && [ -f "$out/root/process" ] || { echo 'verified initramfs lacks required files' >&2; exit 1; }
cp -- "$helper" "$out/root/network-client"
chmod 0755 "$out/root/"{init,agent,process,network-client}
touch -h -d "@$SOURCE_DATE_EPOCH" "$out/root" "$out/root/"{dev,sys,etc,init,agent,process,network-client}
(cd "$out/root" && printf '.\n./dev\n./sys\n./etc\n./init\n./agent\n./process\n./network-client\n' | cpio --quiet --reproducible --owner=0:0 -o -H newc | gzip -n > "$out/initramfs.cpio.gz")
(cd "$out" && sha256sum bzImage initramfs.cpio.gz base.qcow2 > SHA256SUMS)
