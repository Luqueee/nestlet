#!/usr/bin/env bash
set -euo pipefail

if [ "$#" -ne 1 ]; then
    echo 'usage: bash build.sh new-output-directory' >&2
    exit 2
fi
# The image targets the guest architecture. amd64 is built natively and needs an x86-64 Linux
# host; arm64 is cross-built on a Linux host with an aarch64 compiler (`aarch64-linux-gnu-gcc`
# unless NESTLET_OCI_CC names another). NESTLET_OCI_WORKLOAD names an already built static workload
# to use instead of compiling workload.c; no compiler is needed then.
arch=${NESTLET_OCI_ARCH:-amd64}
# NESTLET_OCI_USER sets the image configuration User (default root).
user=${NESTLET_OCI_USER:-0:0}
case $arch in
    amd64)
        [ "$(uname -m)" = x86_64 ] || { echo 'x86_64 Linux host required' >&2; exit 1; }
        cc=${NESTLET_OCI_CC:-gcc} ;;
    arm64) cc=${NESTLET_OCI_CC:-aarch64-linux-gnu-gcc} ;;
    *) echo "NESTLET_OCI_ARCH must be amd64 or arm64, not $arch" >&2; exit 2 ;;
esac
[ "$(uname -s)" = Linux ] || { echo 'Linux host required' >&2; exit 1; }
workload=${NESTLET_OCI_WORKLOAD:-}
if [ -n "$workload" ]; then
    [ -f "$workload" ] && [ -x "$workload" ] || { echo "NESTLET_OCI_WORKLOAD $workload is not an executable file" >&2; exit 1; }
else
    command -v "$cc" >/dev/null || { echo "$cc is required" >&2; exit 1; }
fi
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
out=$(realpath -m -- "$1")
mkdir -- "$out"
export LC_ALL=C TZ=UTC
mkdir -p "$out/layout/blobs/sha256" "$out/staging/lower" "$out/staging/upper"
if [ -n "$workload" ]; then
    install -m 755 -- "$workload" "$out/staging/lower/workload"
else
    "$cc" -static -Os -Wall -Wextra -Werror -Wl,--build-id=none "$here/workload.c" -o "$out/staging/lower/workload"
fi
printf 'preserved lower file\n' > "$out/staging/lower/preserved.txt"
printf 'removed by upper layer\n' > "$out/staging/lower/removed.txt"
: > "$out/staging/upper/.wh.removed.txt"
default_cmd=sentinel
if [[ -n ${NESTLET_CLI_SMOKE_SHELL:-} ]]; then
    install -D -m 755 "$NESTLET_CLI_SMOKE_SHELL" "$out/staging/lower/bin/busybox"
    ln -s busybox "$out/staging/lower/bin/sh"
    default_cmd=default-args
fi
# Explicit archive members and normalized metadata avoid filesystem ordering and timestamps.
for layer in lower upper; do
    if [ "$layer" = lower ]; then
        members=(preserved.txt removed.txt workload)
        if [[ $default_cmd == default-args ]]; then members+=(bin); fi
    else
        members=(.wh.removed.txt)
    fi
    tar --format=ustar --mtime='@0' --owner=0 --group=0 --numeric-owner \
        -C "$out/staging/$layer" -cf "$out/staging/$layer.tar" "${members[@]}"
done
blob() {
    local file=$1 digest size
    digest=$(sha256sum "$file" | cut -d ' ' -f 1)
    size=$(wc -c < "$file" | tr -d ' ')
    cp -- "$file" "$out/layout/blobs/sha256/$digest"
    printf '%s %s\n' "$digest" "$size"
}
read -r lower lower_size < <(blob "$out/staging/lower.tar")
read -r upper upper_size < <(blob "$out/staging/upper.tar")
jq -cn --arg user "$user" --arg arch "$arch" --arg lower "$lower" --arg upper "$upper" --arg command "$default_cmd" '{architecture:$arch,os:"linux",config:{Entrypoint:["/workload"],Cmd:[$command],Env:["FIXTURE=oci"],WorkingDir:"/",User:$user},rootfs:{type:"layers",diff_ids:[("sha256:"+$lower),("sha256:"+$upper)]}}' > "$out/staging/config.json"
read -r config config_size < <(blob "$out/staging/config.json")
jq -cn --arg config "$config" --argjson config_size "$config_size" --arg lower "$lower" --argjson lower_size "$lower_size" --arg upper "$upper" --argjson upper_size "$upper_size" '{schemaVersion:2,mediaType:"application/vnd.oci.image.manifest.v1+json",config:{mediaType:"application/vnd.oci.image.config.v1+json",digest:("sha256:"+$config),size:$config_size},layers:[{mediaType:"application/vnd.oci.image.layer.v1.tar",digest:("sha256:"+$lower),size:$lower_size},{mediaType:"application/vnd.oci.image.layer.v1.tar",digest:("sha256:"+$upper),size:$upper_size}]}' > "$out/staging/manifest.json"
read -r manifest manifest_size < <(blob "$out/staging/manifest.json")
jq -cn --arg arch "$arch" --arg manifest "$manifest" --argjson size "$manifest_size" '{schemaVersion:2,mediaType:"application/vnd.oci.image.index.v1+json",manifests:[{mediaType:"application/vnd.oci.image.manifest.v1+json",digest:("sha256:"+$manifest),size:$size,platform:{architecture:$arch,os:"linux"},annotations:{"org.opencontainers.image.ref.name":"fixture"}}]}' > "$out/layout/index.json"
printf '%s\n' '{"imageLayoutVersion":"1.0.0"}' > "$out/layout/oci-layout"
{
    echo "image architecture: $arch"
    if [ -n "$workload" ]; then echo "workload: prebuilt $workload"; else "$cc" --version | sed -n 1p; fi
    if [ -z "$workload" ]; then ld --version | sed -n 1p; fi
    tar --version | sed -n 1p
    jq --version
    sha256sum --version | sed -n 1p
    if [ -n "$workload" ]; then
        # Only the script itself and the supplied binary exist beside a synced copy of this recipe.
        sha256sum "$0" "$out/staging/lower/workload"
    else
        sha256sum "$here/workload.c" "$here/build.sh" "$out/staging/lower/workload"
    fi
} > "$out/build-info.txt"
(cd "$out/layout" && sha256sum oci-layout index.json blobs/sha256/* > ../SHA256SUMS)
rm -rf -- "$out/staging"
echo "OCI layout: $out/layout"
