#!/bin/bash
# Seal a macOS bundle: write manifest.json with the SHA-256 of its three files.
#
#   seal.sh <bundle-directory> [--guest-build BUILD] [--agent-sha256 HEX]
#
# Run it after the guest has been shut down. The directory must hold exactly disk.img,
# auxiliary.bin and hardware-model.bin and no manifest yet. --guest-build and
# --agent-sha256 are recorded for information only; the runtime verifies the three digests.
# Check the result with: cargo run -p nestlet-vmm --example verify-bundle -- <directory>
set -euo pipefail

usage() { echo "usage: $0 <bundle-directory> [--guest-build BUILD] [--agent-sha256 HEX]" >&2; exit 64; }
[ "$#" -ge 1 ] || usage
dir=$1
shift
guest_build=
agent_sha=
while [ "$#" -gt 0 ]; do
    case "$1" in
        --guest-build) [ "$#" -ge 2 ] || usage; guest_build=$2; shift 2 ;;
        --agent-sha256) [ "$#" -ge 2 ] || usage; agent_sha=$2; shift 2 ;;
        *) usage ;;
    esac
done
case "$guest_build" in *[!A-Za-z0-9._-]*) echo "--guest-build may contain letters, digits, . _ - only" >&2; exit 64 ;; esac
case "$agent_sha" in *[!0-9a-f]*) echo "--agent-sha256 must be lowercase hex" >&2; exit 64 ;; esac
[ -z "$agent_sha" ] || [ "${#agent_sha}" = 64 ] || { echo "--agent-sha256 must be 64 hex digits" >&2; exit 64; }
[ -d "$dir" ] || { echo "not a directory: $dir" >&2; exit 1; }
[ ! -e "$dir/manifest.json" ] || { echo "$dir/manifest.json already exists" >&2; exit 1; }

for name in disk.img auxiliary.bin hardware-model.bin; do
    [ -f "$dir/$name" ] && [ ! -L "$dir/$name" ] || { echo "missing regular file: $dir/$name" >&2; exit 1; }
done
count=$(ls -A "$dir" | wc -l | tr -d ' ')
[ "$count" = 3 ] || { echo "$dir must hold exactly disk.img, auxiliary.bin and hardware-model.bin (found $count entries)" >&2; exit 1; }
size=$(stat -f %z "$dir/disk.img")
[ $((size % 512)) = 0 ] || { echo "disk.img size $size is not a multiple of 512 bytes" >&2; exit 1; }

digest() { shasum -a 256 "$dir/$1" | cut -d' ' -f1; }
tmp=$(mktemp "$dir/.manifest.XXXXXX")
{
    printf '{"version":1,"files":{"disk.img":"%s","auxiliary.bin":"%s","hardware-model.bin":"%s"}' \
        "$(digest disk.img)" "$(digest auxiliary.bin)" "$(digest hardware-model.bin)"
    [ -z "$guest_build" ] || printf ',"guest_build":"%s"' "$guest_build"
    [ -z "$agent_sha" ] || printf ',"agent_sha256":"%s"' "$agent_sha"
    printf '}\n'
} > "$tmp"
chmod 644 "$tmp"
mv "$tmp" "$dir/manifest.json"
echo "sealed $dir (manifest SHA-256 $(shasum -a 256 "$dir/manifest.json" | cut -d' ' -f1))"
