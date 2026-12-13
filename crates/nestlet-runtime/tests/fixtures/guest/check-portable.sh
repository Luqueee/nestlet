#!/usr/bin/env bash
# Boot a readiness fixture on a baseline x86-64 CPU under TCG (no KVM) and require the exact readiness message.
# A guest init that needs host-specific instructions (for example AVX-512) fails here instead of on a runner.
set -euo pipefail

if [ "$#" -ne 1 ]; then
    echo "usage: bash check-portable.sh fixture-directory" >&2
    exit 2
fi
fixture=$(realpath "$1")
cpu=qemu64
for file in bzImage initramfs.cpio.gz base.qcow2; do
    [ -f "$fixture/$file" ] || { echo "missing $fixture/$file" >&2; exit 2; }
done
command -v qemu-system-x86_64 >/dev/null || { echo 'qemu-system-x86_64 is required' >&2; exit 2; }

tmp=$(mktemp -d)
qemu_pid=
cleanup() {
    [ -z "$qemu_pid" ] || kill "$qemu_pid" 2>/dev/null || true
    rm -rf -- "$tmp"
}
trap cleanup EXIT

qemu-img create -q -f qcow2 -b "$fixture/base.qcow2" -F qcow2 "$tmp/overlay.qcow2"
printf 'NESTLET_READY_V1\n' > "$tmp/expected"
qemu-system-x86_64 -accel tcg -cpu "$cpu" -m 256 -smp 1 -nodefaults -no-reboot -display none -net none \
    -kernel "$fixture/bzImage" -initrd "$fixture/initramfs.cpio.gz" -append 'console=ttyS0 panic=-1' \
    -serial "file:$tmp/serial.log" -drive "file=$tmp/overlay.qcow2,if=virtio,format=qcow2" \
    -device virtio-serial-pci -chardev "file,id=control,path=$tmp/control" \
    -device virtserialport,chardev=control,name=nestlet.control &
qemu_pid=$!

# 120 s bounds TCG on a slow host; a healthy boot takes a couple of seconds.
for _ in $(seq 1 600); do
    if [ -f "$tmp/control" ] && cmp -s "$tmp/control" "$tmp/expected"; then
        echo "portable: guest reached readiness on CPU model $cpu (TCG)"
        exit 0
    fi
    kill -0 "$qemu_pid" 2>/dev/null || break
    sleep 0.2
done
echo "not portable: guest did not reach readiness on CPU model $cpu (TCG)" >&2
grep -m3 -E 'invalid opcode|Kernel panic' "$tmp/serial.log" >&2 || true
exit 1
