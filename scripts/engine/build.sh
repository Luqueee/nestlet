#!/usr/bin/env bash
# Builds the static third-party programs of the engine in the pinned Alpine image.
# Usage: scripts/engine/build.sh OUT_DIR [SOURCES_DIR]
# OUT_DIR gets bin/, firmware/ and ovmf.version; SOURCES_DIR caches the downloaded source archives
# (default OUT_DIR/../sources) and is what the release publishes as the engine's sources.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/versions.env"
out=${1:?usage: build.sh OUT_DIR [SOURCES_DIR]}
mkdir -p "$out"
out=$(cd "$out" && pwd)
sources=${2:-$out/../sources}
mkdir -p "$sources"
sources=$(cd "$sources" && pwd)

fetch() { # url sha256
  local file
  file="$sources/$(basename "$1")"
  [ -f "$file" ] || curl -fsSL --retry 3 -o "$file" "$1"
  echo "$2  $file" | sha256sum -c --quiet - || { echo "$file does not match its pinned SHA-256" >&2; rm -f "$file"; exit 1; }
}
fetch "$QEMU_URL" "$QEMU_SHA256"
fetch "$PASST_URL" "$PASST_SHA256"
fetch "$E2FSPROGS_URL" "$E2FSPROGS_SHA256"
fetch "$PCRE2_URL" "$PCRE2_SHA256"

docker run --rm -e ENGINE_JOBS="${ENGINE_JOBS:-4}" \
  -v "$sources":/src:ro -v "$here":/scripts:ro -v "$out":/out \
  "$ALPINE_IMAGE" sh /scripts/container.sh
