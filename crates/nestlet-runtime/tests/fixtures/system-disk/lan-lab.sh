#!/usr/bin/env bash
# Run lan-lab.mjs in a disposable user and network namespace: a bridge br0 with 192.168.77.1/24
# and no uplink. Needs the lab environment of the real tests (NESTLET_HOST_BIN, NESTLET_KERNEL,
# NESTLET_INITRAMFS, NESTLET_BOOT_IMAGE, NESTLET_BLANK_DISK, NESTLET_CACHE_DIR, NESTLET_IMAGE_DIR,
# NESTLET_OVMF_CODE, NESTLET_OVMF_VARS, NESTLET_SYSTEM_DISK_STORE) and NESTLET_SYSTEM_DISK_ID, the
# id of a disk sealed with a LAN-capable agent; also dnsmasq, tcpdump, ip, node, a C compiler and
# /dev/net/tun. A rootless user namespace denies setgroups, which dnsmasq calls at start-up even as
# root: a one-function preload library that accepts the call is built for it.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../../../.." && pwd)
export NESTLET_CLIENT_PACKAGE=${NESTLET_CLIENT_PACKAGE:-$root/packages/client/package.json}
export NESTLET_PROTO_DIR=${NESTLET_PROTO_DIR:-$root/crates/nestlet-runtime/proto}
shim=$(mktemp -d "${TMPDIR:-/tmp}/lan-lab-shim.XXXXXX")
trap 'rm -rf "$shim"' EXIT
printf '#define _GNU_SOURCE\n#include <grp.h>\nint setgroups(size_t n, const gid_t *l) { return 0; }\n' > "$shim/s.c"
cc -shared -fPIC -o "$shim/nosetgroups.so" "$shim/s.c"
export LAN_LAB_PRELOAD=$shim/nosetgroups.so
unshare -Urn bash -c '
  set -e
  ip link set lo up
  ip link add br0 type bridge
  ip addr add 192.168.77.1/24 dev br0
  ip link set br0 up
  echo 0 > /proc/sys/net/ipv4/ip_forward
  exec node "$1/lan-lab.mjs"
' lan-lab "$here"
