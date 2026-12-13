#!/usr/bin/env bash
# Boot the aarch64 fixture under QEMU TCG (a `virt` machine, no KVM) and require the exact
# readiness message on the `nestlet.control` port. This runs the real kernel, init and agent
# on an emulated aarch64 CPU; it says nothing about Virtualization.framework.
set -euo pipefail

if [ "$#" -ne 1 ]; then
    echo "usage: bash check-boot.sh fixture-directory" >&2
    exit 2
fi
fixture=$(realpath "$1")
for file in Image initramfs.cpio.gz base.raw; do
    [ -f "$fixture/$file" ] || { echo "missing $fixture/$file" >&2; exit 2; }
done
command -v qemu-system-aarch64 >/dev/null || { echo 'qemu-system-aarch64 is required' >&2; exit 2; }

tmp=$(mktemp -d)
qemu_pid=
cleanup() {
    [ -z "$qemu_pid" ] || kill "$qemu_pid" 2>/dev/null || true
    rm -rf -- "$tmp"
}
trap cleanup EXIT

cp -- "$fixture/base.raw" "$tmp/root.raw"
printf 'NESTLET_READY_V1\n' > "$tmp/expected"
qemu-system-aarch64 -M virt -accel tcg -cpu cortex-a72 -m 512 -smp 1 -nodefaults -no-reboot -display none \
    -kernel "$fixture/Image" -initrd "$fixture/initramfs.cpio.gz" -append 'console=hvc0 panic=-1' \
    -serial "file:$tmp/serial.log" \
    -drive "file=$tmp/root.raw,if=none,id=root,format=raw" -device virtio-blk-pci,drive=root \
    -device virtio-serial-pci -chardev "file,id=control,path=$tmp/control" \
    -device virtserialport,chardev=control,name=nestlet.control &
qemu_pid=$!

# TCG on a slow host needs a generous bound; a healthy boot takes seconds to a minute.
for _ in $(seq 1 900); do
    if [ -f "$tmp/control" ] && cmp -s "$tmp/control" "$tmp/expected"; then
        echo "boot: guest reached readiness on an emulated aarch64 CPU (QEMU TCG)"
        exit 0
    fi
    kill -0 "$qemu_pid" 2>/dev/null || break
    sleep 0.2
done
echo "boot check failed: no readiness message from the guest" >&2
tail -n 20 "$tmp/serial.log" >&2 || true
exit 1
