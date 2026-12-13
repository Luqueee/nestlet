#!/usr/bin/env bash
# Build and ad-hoc sign nestlet-vz-helper. It needs macOS 13 or later with Swift and the
# Xcode command line tools; on any other host it stops with the reason.
#
#   bash build.sh        # writes .build/release/nestlet-vz-helper
#
# Equivalent manual signing command:
#   codesign --force --sign - --entitlements entitlements.plist .build/release/nestlet-vz-helper
set -euo pipefail

here=$(cd -- "$(dirname -- "$0")" && pwd -P)
if [ "$(uname -s)" != Darwin ]; then
    echo "nestlet-vz-helper builds only on macOS (this host is $(uname -s)); Virtualization.framework does not exist here" >&2
    exit 1
fi
for tool in swift codesign; do
    command -v "$tool" >/dev/null || { echo "$tool not found: install Xcode or the Xcode command line tools" >&2; exit 1; }
done
cd "$here"
swift build -c release
helper=".build/release/nestlet-vz-helper"
codesign --force --sign - --entitlements entitlements.plist "$helper"
codesign --verify --verbose=2 "$helper"
echo "Built and ad-hoc signed $here/$helper"
