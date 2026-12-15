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
trap 'chmod -R u+rwx "$scratch" 2>/dev/null; rm -rf "$scratch"' EXIT  # overlayfs leaves a mode 000 workdir
mkdir -p "$scratch"/{upper,work,lower,images,build,ct}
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
  # Its own build directory too (work area and BuildKit cache): creating directories inside a
  # lower-layer directory of the overlay fails with EIO.
  mkdir -p "$SBX_STORE/build"
  mount --bind "$SBX_SCRATCH/build" "$SBX_STORE/build"
  # A new materialized disk is renamed from the host temporary directory into the cache, and a
  # cache entry is a directory renamed into place: both need one plain mount, not the overlay (a
  # copy of the lab cache keeps the warm entries). The socket path under TMPDIR must stay short.
  mkdir -p "$SBX_STORE/ct"
  mount --bind "$SBX_SCRATCH/ct" "$SBX_STORE/ct"
  mkdir -p "$SBX_STORE/ct/tmp"
  export TMPDIR=$SBX_STORE/ct/tmp
  if [[ -n ${NESTLET_CACHE_DIR:-} ]]; then
    cp -a "$NESTLET_CACHE_DIR" "$SBX_STORE/ct/cache"
    export NESTLET_CACHE_DIR=$SBX_STORE/ct/cache
  fi
  "$@"
' sandbox "$@"
