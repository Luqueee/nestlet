#!/usr/bin/env bash
set -euo pipefail
if [ "$#" -ne 1 ]; then
    echo 'usage: bash check.sh new-check-directory' >&2
    exit 2
fi
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
arch=${NESTLET_OCI_ARCH:-amd64}
check=$(realpath -m -- "$1")
mkdir -- "$check"
bash "$here/build.sh" "$check/build"
layout="$check/build/layout"
(cd "$layout" && sha256sum -c ../SHA256SUMS)
verify() {
    local descriptor=$1 digest size file
    digest=$(jq -er '.digest | select(startswith("sha256:")) | ltrimstr("sha256:")' <<< "$descriptor")
    size=$(jq -er '.size | select(type == "number" and . >= 0)' <<< "$descriptor")
    file="$layout/blobs/sha256/$digest"
    printf '%s  %s\n' "$digest" "$file" | sha256sum -c -
    [ "$(wc -c < "$file")" -eq "$size" ]
}
index="$layout/index.json"
jq -e '.schemaVersion == 2 and (.manifests | length == 1) and .manifests[0].platform == {architecture:$arch,os:"linux"}' --arg arch "$arch" "$index" > /dev/null
manifest_desc=$(jq -c '.manifests[0]' "$index")
verify "$manifest_desc"
manifest="$layout/blobs/sha256/$(jq -r '.digest | ltrimstr("sha256:")' <<< "$manifest_desc")"
jq -e '.schemaVersion == 2 and (.layers | length == 2) and all(.layers[]; .mediaType == "application/vnd.oci.image.layer.v1.tar")' "$manifest" > /dev/null
config_desc=$(jq -c '.config' "$manifest")
verify "$config_desc"
config="$layout/blobs/sha256/$(jq -r '.digest | ltrimstr("sha256:")' <<< "$config_desc")"
jq -e --arg arch "$arch" '.architecture == $arch and .os == "linux" and .config.Entrypoint == ["/workload"] and .config.Cmd == ["sentinel"]' "$config" > /dev/null
for i in 0 1; do
    desc=$(jq -c ".layers[$i]" "$manifest")
    verify "$desc"
    digest=$(jq -r '.digest | ltrimstr("sha256:")' <<< "$desc")
    [ "$(jq -r ".rootfs.diff_ids[$i]" "$config")" = "sha256:$digest" ]
    cp -- "$layout/blobs/sha256/$digest" "$check/$i.tar"
done
[ "$(tar -tf "$check/0.tar")" = "$(printf 'preserved.txt\nremoved.txt\nworkload')" ]
[ "$(tar -tf "$check/1.tar")" = '.wh.removed.txt' ]
[ "$(tar -xOf "$check/0.tar" preserved.txt)" = 'preserved lower file' ]
[ "$(tar -xOf "$check/0.tar" removed.txt)" = 'removed by upper layer' ]
[ "$(tar -xOf "$check/1.tar" .wh.removed.txt | wc -c)" -eq 0 ]
mkdir -- "$check/extracted"
tar -xf "$check/0.tar" -C "$check/extracted" workload
# Only a workload for this host's architecture can run here.
if [ "$arch" = amd64 ] && [ "$(uname -m)" = x86_64 ]; then
    [ "$("$check/extracted/workload" explicit argument)" = 'oci fixture workload explicit argument' ]
fi
echo 'Fixture check passed; no image metadata command was executed.'
