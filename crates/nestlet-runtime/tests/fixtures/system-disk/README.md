# Debian 13 system disk fixture

`build.sh` seals the official Debian 13 `genericcloud` image as a Nestlet system disk. It boots the image once under QEMU/KVM with a cloud-init seed that installs the guest agent as `nestlet-agent.service` (enabled, restarted on failure), clears `/etc/machine-id` and the SSH host keys, adds a `ssh.service` drop-in that runs `ssh-keygen -A` before `sshd -t`, configures every `en*`/`eth*` interface for DHCPv4 with `systemd-networkd`, disables cloud-init and powers off. No root is needed. Each instance therefore generates its own machine ID and SSH host keys on first boot, in its private overlay; the sealed disk is only read.

```sh
cargo build --release --locked -p nestlet-agent --target x86_64-unknown-linux-gnu \
  --config 'build.rustflags=["-C","target-feature=+crt-static"]'
curl -fLO https://cloud.debian.org/images/cloud/trixie/latest/debian-13-genericcloud-amd64.qcow2
curl -fL https://cloud.debian.org/images/cloud/trixie/latest/SHA512SUMS | grep genericcloud-amd64.qcow2 | sha512sum -c
tests/fixtures/system-disk/build.sh debian-13-genericcloud-amd64.qcow2 \
  target/x86_64-unknown-linux-gnu/release/nestlet-agent /data/nestlet/debian13-nestlet.qcow2
NESTLET_SYSTEM_DISK=/data/nestlet/debian13-nestlet.qcow2 \
  cargo test -p nestlet-runtime --test system_disk -- --ignored --test-threads=1
```

The agent must be a static x86-64 Linux binary. The musl target does not build today. The image is a moving `latest` link: the SHA-512 check pins the bytes you downloaded, not the next release. The sealed disk, the agent binary and the OVMF files are inputs you provide; nothing is downloaded by the tests. The tests need `qemu-system-x86_64`, `qemu-img`, `/dev/kvm` and OVMF (`NESTLET_OVMF_CODE`, `NESTLET_OVMF_VARS` override the Arch Linux paths).

Verified on one host (Linux x86-64, QEMU with KVM, OVMF 4M, Debian 13 `genericcloud` as of 2026-12-14): boot with the guest's own `deb13` kernel, systemd as PID 1, the agent service active and enabled, guest-root processes, control after the guest's NIC goes down, two concurrent instances with distinct machine IDs and SSH host keys, graceful shutdown and seal into chained generations with stage rollback, and the sealed disk unmodified. Bridge or TAP attachment, DHCP, SSH authentication, firewall and VPN behavior, and other distributions are not covered by these tests.
