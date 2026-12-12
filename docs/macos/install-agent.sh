#!/bin/sh
# Run INSIDE the guest as root: sh install-agent.sh /path/nestlet-agent /path/dev.nestlet.agent.plist
set -eu
BIN=${1:?agent binary}; PLIST=${2:?plist}
L=dev.nestlet.agent; DST=/Library/LaunchDaemons/$L.plist
mkdir -p /usr/local/libexec
launchctl bootout system/$L 2>/dev/null || true
install -m 755 -o root -g wheel "$BIN" /usr/local/libexec/nestlet-agent
xattr -d com.apple.quarantine /usr/local/libexec/nestlet-agent 2>/dev/null || true
install -m 644 -o root -g wheel "$PLIST" "$DST"
launchctl bootstrap system "$DST"
launchctl print system/$L | grep -E 'state|pid'
