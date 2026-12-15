#!/usr/bin/env bash
# Seal a build disk: the Debian system disk of build.sh plus BuildKit, runc, `nestlet-build` and `nestlet-commit`.
# Usage: build-builder.sh BASE.qcow2 AGENT_BINARY BUILDKIT.tar.gz RUNC_BINARY OUTPUT.qcow2
# The two downloads are pinned by SHA-256 below. The BuildKit pin was recorded from the v0.35.2
# release asset when this script was written (the release publishes no checksum file); runc's
# comes from its published runc.sha256sum.
set -Eeuo pipefail
base=$1 agent=$2 buildkit=$3 runc=$4 out=$5
here=$(cd "$(dirname "$0")" && pwd)
echo "4c4f173e211d644cc02b04f6af5701d570888edcc28509e2b2835fa1cff49b67  $buildkit" | sha256sum -c -
echo "84da88622bbfa6dcccf52262ef52e81847ff5831190be71fdc7db1358bd199a4  $runc" | sha256sum -c -
extra=$(mktemp -d "${TMPDIR:-/tmp}/nestlet-builder.XXXXXX")
trap 'rm -rf "$extra"' EXIT
mkdir "$extra/builder"
tar -xzf "$buildkit" -C "$extra/builder"
cp "$runc" "$extra/builder/runc"
cp "$here/builder/nestlet-build" "$here/builder/nestlet-commit" "$extra/builder/"
cat > "$extra/runcmd" <<'R'
  - install -m 0755 /mnt/seed/builder/bin/buildkitd /mnt/seed/builder/bin/buildctl /usr/local/bin/
  - install -m 0755 /mnt/seed/builder/runc /usr/local/bin/runc
  - install -m 0755 /mnt/seed/builder/nestlet-build /mnt/seed/builder/nestlet-commit /usr/local/bin/
R
SEED_EXTRA_DIR=$extra SEED_EXTRA_RUNCMD=$extra/runcmd "$here/build.sh" "$base" "$agent" "$out"
