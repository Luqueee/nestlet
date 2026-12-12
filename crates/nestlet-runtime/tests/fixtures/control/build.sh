#!/usr/bin/env bash
set -euo pipefail
if [ "$#" -ne 3 ]; then
    echo 'usage: bash build.sh readiness-fixture-directory pinned-agent-binary new-output-directory' >&2
    exit 2
fi
base=$(realpath "$1")
agent=$(realpath "$2")
out=$(realpath -m "$3")
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
printf '%s  %s\n' 08450c2a4dfd0fb752ad917b56d0c49b9a7f5b3ee92a614e5d3b824009cc4cba "$base/bzImage" | sha256sum -c -
printf '%s  %s\n' a868962514df6e6678042c72d4eebca7b842a2e4edd1df7e00bdf626a6fac15c "$base/base.qcow2" | sha256sum -c -
printf '%s  %s\n' 95d3cdaf108463f9b6a3dab6beed99a258be1ea2b2ae629f7ef79facba4a9acb "$agent" | sha256sum -c -
mkdir -- "$out"
export LC_ALL=C TZ=UTC SOURCE_DATE_EPOCH=1765756800
mkdir -p "$out/root/dev" "$out/root/sys" "$out/root/etc"
cp -- "$base/bzImage" "$base/base.qcow2" "$out/"
cp -- "$agent" "$out/root/agent"
chmod 0755 "$out/root/agent"
gcc -static -Os -Wall -Wextra -Werror -Wl,--build-id=none "$here/init.c" -o "$out/root/init"
gcc -static -Os -Wall -Wextra -Werror -Wl,--build-id=none "$here/process.c" -o "$out/root/process"
touch -h -d "@$SOURCE_DATE_EPOCH" "$out/root" "$out/root/dev" "$out/root/sys" "$out/root/etc" "$out/root/init" "$out/root/agent" "$out/root/process"
(cd "$out/root" && printf '.\n./dev\n./sys\n./etc\n./init\n./agent\n./process\n' | cpio --quiet --reproducible --owner=0:0 -o -H newc | gzip -n > "$out/initramfs.cpio.gz")
(cd "$out" && sha256sum bzImage initramfs.cpio.gz base.qcow2 > SHA256SUMS)
