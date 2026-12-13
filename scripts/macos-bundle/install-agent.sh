#!/bin/sh
# Install the Nestlet agent as a LaunchDaemon inside a macOS guest.
#
#   sudo sh install-agent.sh <nestlet-agent binary> <dev.nestlet.agent.plist>
#
# Run it as root in the guest, with both files copied there. It installs the binary at
# /usr/local/libexec/nestlet-agent and the plist in /Library/LaunchDaemons and prints
# the binary's SHA-256. It does not start the agent: launchd starts it at the next boot,
# with nobody logged in. The agent has no KeepAlive on purpose: the host accepts one control
# connection per boot, so a restarted agent could not be reached; the runtime treats the end
# of the control stream as the end of the guest session.
set -eu

[ "$(id -u)" = 0 ] || { echo "run as root" >&2; exit 1; }
[ "$#" = 2 ] || { echo "usage: $0 <nestlet-agent> <dev.nestlet.agent.plist>" >&2; exit 64; }
agent=$1
plist=$2
[ -f "$agent" ] || { echo "no such file: $agent" >&2; exit 1; }
[ -f "$plist" ] || { echo "no such file: $plist" >&2; exit 1; }

install -d -o root -g wheel -m 755 /usr/local/libexec
install -o root -g wheel -m 755 "$agent" /usr/local/libexec/nestlet-agent
install -o root -g wheel -m 644 "$plist" /Library/LaunchDaemons/dev.nestlet.agent.plist
plutil -lint /Library/LaunchDaemons/dev.nestlet.agent.plist >/dev/null
shasum -a 256 /usr/local/libexec/nestlet-agent
