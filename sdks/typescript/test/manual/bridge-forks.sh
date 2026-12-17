#!/usr/bin/env bash
# Runs bridge-forks.mjs in a disposable user and network namespace with a bridge br0
# (192.168.78.1/24, no uplink) and dnsmasq on it. Needs the real-test lab variables (README,
# "Real-host tests"), a built SDK (`npm run build`), dnsmasq, ip, a C compiler and /dev/net/tun.
# A rootless user namespace refuses setgroups, which dnsmasq calls at start-up: a one-function
# preload library accepts the call.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
shim=$(mktemp -d "${TMPDIR:-/tmp}/bridge-forks-shim.XXXXXX")
trap 'rm -rf "$shim"' EXIT
printf '#define _GNU_SOURCE\n#include <grp.h>\nint setgroups(size_t n, const gid_t *l) { return 0; }\n' >"$shim/s.c"
cc -shared -fPIC -o "$shim/nosetgroups.so" "$shim/s.c"
export BRIDGE_FORKS_PRELOAD=$shim/nosetgroups.so
unshare -Urn bash -c '
  set -e
  ip link set lo up
  ip link add br0 type bridge
  ip addr add 192.168.78.1/24 dev br0
  ip link set br0 up
  exec node "$1/bridge-forks.mjs"
' bridge-forks "$here"
