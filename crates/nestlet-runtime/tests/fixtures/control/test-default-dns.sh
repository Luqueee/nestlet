#!/usr/bin/env bash
set -euo pipefail

: "${NESTLET_CONTROL_SMOKE_FIXTURE:?set NESTLET_CONTROL_SMOKE_FIXTURE to the network fixture}"
: "${NESTLET_NETWORK_HELPER:?set NESTLET_NETWORK_HELPER to the network helper}"
for command in unshare mount ip rustup mktemp; do
    command -v "$command" >/dev/null || { echo "required command not found: $command" >&2; exit 1; }
done
root=$(cd "$(dirname "$0")/../../../../.." && pwd -P)
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
printf 'nameserver 127.0.0.1\noptions timeout:1 attempts:1\n' > "$tmp/resolv.conf"
# Retain the original namespaces so the test can reject an unisolated invocation.
exec 8</proc/self/ns/mnt 9</proc/self/ns/net
unshare --user --map-root-user --net --mount bash -ec '
    mount --make-rprivate /
    mount --bind "$1/resolv.conf" /etc/resolv.conf
    ip link set lo up
    cd "$2"
    exec rustup run 1.99.1 cargo test -p nestlet-runtime --test real_qemu \
        "${3:-real_qemu_default_dns_forwarder}" --locked --offline -- --ignored --nocapture
' bash "$tmp" "$root" "${1:-real_qemu_default_dns_forwarder}"
