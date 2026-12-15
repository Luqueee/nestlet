#!/usr/bin/env bash
# Run a command in a private user, PID and mount namespace with its own copy-on-write view of the
# lab disk store, so real-host runs can go side by side without seeing each other's QEMU
# processes or touching each other's volumes, images and build work.
#
#   scripts/real-sandbox.sh <command> [args...]
#
# Needs the lab environment of the real tests (NESTLET_SYSTEM_DISK_STORE among them), /dev/kvm,
# and an unprivileged overlayfs (Linux 5.11+). Inside, NESTLET_IMAGE_DIR is a fresh empty
# directory and a pgrep of QEMU sees only the sandbox's own processes. Writes go to a scratch
# directory that is removed on exit; the lab store itself is never modified.
set -euo pipefail
store=${NESTLET_SYSTEM_DISK_STORE:?NESTLET_SYSTEM_DISK_STORE is not set}
scratch=$(mktemp -d /tmp/sbx.XXXXXX)
trap 'rm -rf "$scratch"' EXIT
mkdir -p "$scratch"/{upper,work,lower,images}
export SBX_STORE=$store SBX_SCRATCH=$scratch
unshare --user --map-root-user --pid --fork --mount --mount-proc bash -c '
  set -euo pipefail
  mount --bind "$SBX_STORE" "$SBX_SCRATCH/lower"
  mount -t overlay overlay -o "lowerdir=$SBX_SCRATCH/lower,upperdir=$SBX_SCRATCH/upper,workdir=$SBX_SCRATCH/work" "$SBX_STORE"
  # An empty image catalog on its own mount: the host renames directories inside it, which
  # an overlay refuses for directories that exist in the lower layer (EXDEV).
  mkdir -p "$SBX_STORE/images"
  mount --bind "$SBX_SCRATCH/images" "$SBX_STORE/images"
  export NESTLET_IMAGE_DIR=$SBX_STORE/images
  "$@"
' sandbox "$@"
