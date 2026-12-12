#!/usr/bin/env bash
set -euo pipefail

if [ "$#" -ne 1 ]; then
    echo 'usage: bash build.sh new-output-directory' >&2
    exit 2
fi
[ "$(uname -m)" = x86_64 ] || { echo 'x86_64 Linux host required' >&2; exit 1; }
[ "$(uname -s)" = Linux ] || { echo 'Linux host required' >&2; exit 1; }
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
out=$(realpath -m -- "$1")
mkdir -- "$out"
export LC_ALL=C TZ=UTC
mkdir -p "$out/layout/blobs/sha256" "$out/staging/lower" "$out/staging/upper"
gcc -static -Os -Wall -Wextra -Werror -Wl,--build-id=none "$here/workload.c" -o "$out/staging/lower/workload"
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
jq -cn --arg lower "$lower" --arg upper "$upper" --arg command "$default_cmd" '{architecture:"amd64",os:"linux",config:{Entrypoint:["/workload"],Cmd:[$command],Env:["FIXTURE=oci"],WorkingDir:"/",User:"0:0"},rootfs:{type:"layers",diff_ids:[("sha256:"+$lower),("sha256:"+$upper)]}}' > "$out/staging/config.json"
read -r config config_size < <(blob "$out/staging/config.json")
jq -cn --arg config "$config" --argjson config_size "$config_size" --arg lower "$lower" --argjson lower_size "$lower_size" --arg upper "$upper" --argjson upper_size "$upper_size" '{schemaVersion:2,mediaType:"application/vnd.oci.image.manifest.v1+json",config:{mediaType:"application/vnd.oci.image.config.v1+json",digest:("sha256:"+$config),size:$config_size},layers:[{mediaType:"application/vnd.oci.image.layer.v1.tar",digest:("sha256:"+$lower),size:$lower_size},{mediaType:"application/vnd.oci.image.layer.v1.tar",digest:("sha256:"+$upper),size:$upper_size}]}' > "$out/staging/manifest.json"
read -r manifest manifest_size < <(blob "$out/staging/manifest.json")
jq -cn --arg manifest "$manifest" --argjson size "$manifest_size" '{schemaVersion:2,mediaType:"application/vnd.oci.image.index.v1+json",manifests:[{mediaType:"application/vnd.oci.image.manifest.v1+json",digest:("sha256:"+$manifest),size:$size,platform:{architecture:"amd64",os:"linux"},annotations:{"org.opencontainers.image.ref.name":"fixture"}}]}' > "$out/layout/index.json"
printf '%s\n' '{"imageLayoutVersion":"1.0.0"}' > "$out/layout/oci-layout"
{
    gcc --version | head -n 1
    ld --version | head -n 1
    tar --version | head -n 1
    jq --version
    sha256sum --version | head -n 1
    sha256sum "$here/workload.c" "$here/build.sh" "$out/staging/lower/workload"
} > "$out/build-info.txt"
(cd "$out/layout" && sha256sum oci-layout index.json blobs/sha256/* > ../SHA256SUMS)
rm -rf -- "$out/staging"
echo "OCI layout: $out/layout"
