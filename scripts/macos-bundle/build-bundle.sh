#!/bin/bash
# Build a sealed macOS bundle from a restore image, on an Apple silicon Mac running macOS 27
# or later (the framework's first-boot provisioning needs it).
#
#   build-bundle.sh --restore-image FILE.ipsw --agent nestlet-agent --output NEW-DIR \
#                   --user NAME --password-file FILE [--helper PATH] [--disk-gib N]
#
# Inputs you supply: a restore image (obtained from Apple, under their terms), the macOS
# nestlet-agent binary (cargo build --release -p nestlet-agent, on this Mac), and the name
# and password (in a file) of the administrator account the guest gets. Steps:
#   1. install: nestlet-vz-helper install creates the disk, auxiliary storage and hardware model.
#   2. provision: nestlet-vz-helper provision boots the guest once, with a graphics device and a
#      NAT network and no window, so the framework creates the account and turns Remote Login on.
#   3. agent: over SSH, install-agent.sh puts the agent and its LaunchDaemon in the guest.
#   4. shutdown the guest, then seal.sh writes the manifest.
# The account, its password and Remote Login stay in the bundle's disk. Instances run by the
# runtime have no network device. On any failure the output directory is removed.
set -euo pipefail

here=$(cd -- "$(dirname -- "$0")" && pwd -P)
helper=$here/../../helpers/vz/.build/release/nestlet-vz-helper
restore= agent= output= user= pwfile= disk_gib=64
usage() {
    echo "usage: $0 --restore-image FILE --agent FILE --output NEW-DIR --user NAME --password-file FILE [--helper PATH] [--disk-gib N]" >&2
    exit 64
}
while [ "$#" -gt 0 ]; do
    [ "$#" -ge 2 ] || usage
    case "$1" in
        --restore-image) restore=$2 ;;
        --agent) agent=$2 ;;
        --output) output=$2 ;;
        --user) user=$2 ;;
        --password-file) pwfile=$2 ;;
        --helper) helper=$2 ;;
        --disk-gib) disk_gib=$2 ;;
        *) usage ;;
    esac
    shift 2
done
[ -n "$restore" ] && [ -n "$agent" ] && [ -n "$output" ] && [ -n "$user" ] && [ -n "$pwfile" ] || usage
[ "$(uname -s)" = Darwin ] && [ "$(uname -m)" = arm64 ] || { echo "needs an Apple silicon Mac" >&2; exit 1; }
for file in "$restore" "$agent" "$pwfile" "$helper" "$here/install-agent.sh" "$here/dev.nestlet.agent.plist" "$here/seal.sh"; do
    [ -f "$file" ] || { echo "no such file: $file" >&2; exit 1; }
done
[ -x "$helper" ] || { echo "helper is not executable: $helper (build it with helpers/vz/build.sh)" >&2; exit 1; }
[ ! -e "$output" ] || { echo "$output already exists" >&2; exit 1; }
restore=$(cd "$(dirname "$restore")" && pwd -P)/$(basename "$restore")
pwfile=$(cd "$(dirname "$pwfile")" && pwd -P)/$(basename "$pwfile")
agent=$(cd "$(dirname "$agent")" && pwd -P)/$(basename "$agent")
mkdir -p "$(dirname "$output")"
output=$(cd "$(dirname "$output")" && pwd -P)/$(basename "$output")

work=$(mktemp -d)
helper_pid=
ok=0
cleanup() {
    [ -z "$helper_pid" ] || kill "$helper_pid" 2>/dev/null || true
    rm -rf "$work"
    [ "$ok" = 1 ] || { rm -rf "$output"; echo "failed; removed $output" >&2; }
}
trap cleanup EXIT

printf '#!/bin/sh\ncat "%s"\n' "$pwfile" > "$work/askpass"
chmod 700 "$work/askpass"
ssh_options="-o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o PubkeyAuthentication=no -o PreferredAuthentications=password,keyboard-interactive -o ConnectTimeout=5"
guest_ssh() { SSH_ASKPASS="$work/askpass" SSH_ASKPASS_REQUIRE=force DISPLAY=:0 ssh $ssh_options "$user@$ip" "$@"; }
guest_scp() { SSH_ASKPASS="$work/askpass" SSH_ASKPASS_REQUIRE=force DISPLAY=:0 scp $ssh_options "$@"; }

echo "1/4 install (several minutes)"
"$helper" install --restore-image "$restore" --output "$output" --disk-gib "$disk_gib" 2>&1 | tee "$work/install.log" >&2
build=$(sed -n 's/.*installed macOS \([A-Za-z0-9._-]*\) into .*/\1/p' "$work/install.log" | tail -1)
[ -n "$build" ] || { echo "install did not report the macOS build" >&2; exit 1; }

echo "2/4 provision the account $user (first boot)"
"$helper" provision --bundle "$output" --user "$user" --password-file "$pwfile" 2> "$work/provision.log" &
helper_pid=$!
mac=
for _ in $(seq 1 60); do
    mac=$(sed -n 's/.*guest MAC \([0-9a-f:]*\)$/\1/p' "$work/provision.log" | head -1)
    [ -z "$mac" ] || break
    kill -0 "$helper_pid" 2>/dev/null || { cat "$work/provision.log" >&2; echo "provision exited early" >&2; exit 1; }
    sleep 1
done
[ -n "$mac" ] || { echo "the helper did not report the guest MAC" >&2; exit 1; }
# The lease file strips leading zeros from each octet.
lease_mac=$(echo "$mac" | awk -F: '{for (i = 1; i <= NF; i++) { sub(/^0/, "", $i); printf "%s%s", $i, (i < NF ? ":" : "") }}')
ip=
for _ in $(seq 1 90); do
    ip=$(awk -F= -v mac="$lease_mac" '/ip_address=/{ip=$2} /hw_address=/{hw=$2; sub(/^1,/, "", hw); if (hw == mac) found=ip} END{print found}' /var/db/dhcpd_leases 2>/dev/null || true)
    [ -z "$ip" ] || break
    kill -0 "$helper_pid" 2>/dev/null || { cat "$work/provision.log" >&2; echo "provision exited early" >&2; exit 1; }
    sleep 5
done
[ -n "$ip" ] || { echo "no DHCP lease for $mac" >&2; exit 1; }
echo "    guest $ip ($mac); waiting for SSH"
ready=
for _ in $(seq 1 90); do
    if guest_ssh true </dev/null 2>/dev/null; then ready=1; break; fi
    kill -0 "$helper_pid" 2>/dev/null || { echo "provision exited early" >&2; exit 1; }
    sleep 5
done
[ -n "$ready" ] || { echo "SSH to $user@$ip did not come up" >&2; exit 1; }

echo "3/4 install the agent"
guest_scp "$agent" "$here/install-agent.sh" "$here/dev.nestlet.agent.plist" "$user@$ip:/tmp/"
installed=$(guest_ssh "sudo -S -p '' sh /tmp/install-agent.sh /tmp/$(basename "$agent") /tmp/dev.nestlet.agent.plist" < "$pwfile")
expected=$(shasum -a 256 "$agent" | cut -d' ' -f1)
agent_sha=$(echo "$installed" | awk '{print $1}' | tail -1)
[ "$agent_sha" = "$expected" ] || { echo "installed agent digest $agent_sha differs from $expected" >&2; exit 1; }

echo "4/4 shut the guest down and seal"
guest_ssh "sudo -S -p '' sh -c 'sync; shutdown -h now'" < "$pwfile" || true
for _ in $(seq 1 60); do
    kill -0 "$helper_pid" 2>/dev/null || break
    sleep 2
done
if kill -0 "$helper_pid" 2>/dev/null; then echo "the guest did not shut down" >&2; exit 1; fi
status=0
wait "$helper_pid" || status=$?
helper_pid=
[ "$status" = 0 ] || { echo "provision helper exited with $status" >&2; exit 1; }
"$here/seal.sh" "$output" --guest-build "$build" --agent-sha256 "$agent_sha"
ok=1
echo "bundle ready: $output (macOS $build, agent $agent_sha)"
