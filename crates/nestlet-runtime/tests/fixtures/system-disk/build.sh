#!/usr/bin/env bash
# Seal a Debian cloud image as a Nestlet system disk: install the guest agent as a systemd
# service, give every instance its own machine ID and SSH host keys, disable cloud-init and
# power off. Needs qemu-system-x86_64 with KVM, qemu-img, genisoimage and OVMF; no root.
# Usage: build.sh BASE.qcow2 AGENT_BINARY OUTPUT.qcow2 [OVMF_CODE OVMF_VARS]
# Optional: SEED_EXTRA_DIR is copied into the seed (mounted at /mnt/seed while it runs) and
# SEED_EXTRA_RUNCMD is a file of cloud-init `runcmd` lines (`  - cmd`) run after the agent install.
set -Eeuo pipefail
base=$1 agent=$2 out=$3
code=${4:-/usr/share/edk2/x64/OVMF_CODE.4m.fd} vars=${5:-/usr/share/edk2/x64/OVMF_VARS.4m.fd}
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d "${TMPDIR:-/tmp}/nestlet-system-disk.XXXXXX")
trap 'rm -rf "$work"' EXIT
# An agent that uses AVX-512 outside runtime-dispatched code (typically a static glibc from a
# CPU-tuned distribution) dies with an invalid opcode on CPUs without it. Static-pie musl has none.
if command -v objdump >/dev/null && grep -qE 'zmm|__memcpy_evex' < <(objdump -d "$agent"); then
  echo "$agent contains AVX-512 code: build it with --target x86_64-unknown-linux-musl" >&2; exit 1
fi
mkdir "$work/seed"
cp "$agent" "$work/seed/nestlet-agent"
cp "$here/nestlet-agent.service" "$work/seed/"
[ -z "${SEED_EXTRA_DIR:-}" ] || cp -R "$SEED_EXTRA_DIR"/. "$work/seed/"
echo "instance-id: nestlet-seal" > "$work/seed/meta-data"
cat > "$work/seed/user-data" <<'U'
#cloud-config
ssh_pwauth: false
disable_root: true
runcmd:
  - rm -f /etc/network/interfaces.d/50-cloud-init /etc/netplan/50-cloud-init.yaml /etc/systemd/network/10-cloud-init-*.network
  - mkdir -p /etc/systemd/network
  - printf '[Match]\nName=en* eth*\n\n[Network]\nDHCP=no\nLinkLocalAddressing=no\nIPv6AcceptRA=no\n' > /etc/systemd/network/10-nestlet-lan.network
  - systemctl enable systemd-networkd.service
  - mkdir -p /mnt/seed
  - mount -o ro /dev/disk/by-label/cidata /mnt/seed
  - install -m 0755 /mnt/seed/nestlet-agent /usr/local/bin/nestlet-agent
  - install -m 0644 /mnt/seed/nestlet-agent.service /etc/systemd/system/nestlet-agent.service
  - systemctl enable nestlet-agent.service
  #EXTRA#
  - umount /mnt/seed
  - mkdir -p /etc/systemd/system/ssh.service.d
  - printf '[Service]\nExecStartPre=\nExecStartPre=/usr/bin/ssh-keygen -A\nExecStartPre=/usr/sbin/sshd -t\n' > /etc/systemd/system/ssh.service.d/hostkeys.conf
  - rm -f /etc/ssh/ssh_host_*
  - touch /etc/cloud/cloud-init.disabled
  - truncate -s 0 /etc/machine-id
  - rm -f /var/lib/dbus/machine-id
  - sync
power_state:
  mode: poweroff
  timeout: 30
  condition: true
U
if [ -n "${SEED_EXTRA_RUNCMD:-}" ]; then
  sed -i -e "/#EXTRA#/{r $SEED_EXTRA_RUNCMD" -e "d}" "$work/seed/user-data"
else
  sed -i "/#EXTRA#/d" "$work/seed/user-data"
fi
genisoimage -quiet -output "$work/seed.iso" -volid cidata -joliet -rock "$work/seed"
qemu-img create -q -f qcow2 -F qcow2 -b "$(realpath "$base")" "$work/disk.qcow2"
cp "$vars" "$work/vars.fd"
timeout 600 qemu-system-x86_64 -enable-kvm -cpu host -machine q35 -m 1024 -smp 2 \
  -nodefaults -no-reboot -display none -serial "file:$work/console.log" -nic user \
  -drive "if=pflash,format=raw,unit=0,readonly=on,file=$code" \
  -drive "if=pflash,format=raw,unit=1,file=$work/vars.fd" \
  -drive "file=$work/disk.qcow2,if=virtio,format=qcow2" \
  -drive "file=$work/seed.iso,if=virtio,format=raw,readonly=on" || {
    tail -40 "$work/console.log" >&2; echo "sealing boot failed" >&2; exit 1; }
qemu-img convert -O qcow2 "$work/disk.qcow2" "$out.tmp"
mv "$out.tmp" "$out"
echo "sealed $out"
