# Debian 13 system disk fixture

`build.sh` seals the official Debian 13 `genericcloud` image as a Nestlet system disk. It boots the image once under QEMU/KVM with a cloud-init seed that installs the guest agent as `nestlet-agent.service` (enabled, restarted on failure), clears `/etc/machine-id` and the SSH host keys, adds a `ssh.service` drop-in that runs `ssh-keygen -A` before `sshd -t`, leaves every `en*`/`eth*` interface up and unaddressed with `systemd-networkd` (`10-nestlet-lan.network`: no DHCP, no link-local; the agent writes the real configuration, see below), disables cloud-init and powers off. No root is needed. Each instance therefore generates its own machine ID and SSH host keys on first boot, in its private overlay; the sealed disk is only read.

The agent is built for musl on purpose: a `+crt-static` glibc build links the distribution's `libc.a`, and where that is tuned for the build machine's CPU (CachyOS `znver4` packages, for one) its startup code contains AVX-512 and the agent dies with an invalid opcode on any CPU without it, such as an Intel desktop part. `build.sh` refuses such an agent.

```sh
cargo build --release --locked -p nestlet-agent --target x86_64-unknown-linux-musl
curl -fLO https://cloud.debian.org/images/cloud/trixie/latest/debian-13-genericcloud-amd64.qcow2
curl -fL https://cloud.debian.org/images/cloud/trixie/latest/SHA512SUMS | grep genericcloud-amd64.qcow2 | sha512sum -c
tests/fixtures/system-disk/build.sh debian-13-genericcloud-amd64.qcow2 \
  target/x86_64-unknown-linux-musl/release/nestlet-agent /data/nestlet/debian13-nestlet.qcow2
NESTLET_SYSTEM_DISK=/data/nestlet/debian13-nestlet.qcow2 \
  cargo test -p nestlet-runtime --test system_disk -- --ignored --test-threads=1
```

The agent must be a static x86-64 Linux binary. The musl target does not build today. The image is a moving `latest` link: the SHA-512 check pins the bytes you downloaded, not the next release. The sealed disk, the agent binary and the OVMF files are inputs you provide; nothing is downloaded by the tests. The tests need `qemu-system-x86_64`, `qemu-img`, `/dev/kvm` and OVMF (`NESTLET_OVMF_CODE`, `NESTLET_OVMF_VARS` override the Arch Linux paths).

Verified on one host (Linux x86-64, QEMU with KVM, OVMF 4M, Debian 13 `genericcloud` as of 2026-12-14): boot with the guest's own `deb13` kernel, systemd as PID 1, the agent service active and enabled, guest-root processes, control after the guest's NIC goes down, two concurrent instances with distinct machine IDs and SSH host keys, graceful shutdown and seal into chained generations with stage rollback, and the sealed disk unmodified. Bridge or TAP attachment, DHCP, SSH authentication, firewall and VPN behavior, and other distributions are not covered by these tests.

## LAN networking

The agent (`CAPABILITY_LAN_NETWORK`) configures the NIC the host names by MAC address, or the only Ethernet NIC for user-mode NAT, through `ConfigureLan` and reports it through `ObserveLan`. It writes `/run/systemd/network/05-nestlet-lan.network` (matched by MAC, sorted before the default unit) and runs `networkctl reload` and `reconfigure`; networkd owns the DHCP client and its renewals (`ClientIdentifier=mac`, because disks cloned from one image share a machine ID and the default client ID is derived from it). A static unit has `DHCP=no`, the explicit `Address=`, `Gateway=` and `DNS=`. What is reported comes from the kernel (`getifaddrs`, `/proc/net/route`) and networkd's own per-link state (`/run/systemd/netif/links/<ifindex>`), not from the request: a static configuration is CONFIGURED only when its address, default route and exactly its resolvers are in effect. Before it applies a static address the agent probes it with RFC 5227 ARP probes on a raw `AF_PACKET` socket (3 probes, 250 ms apart, 500 ms of listening) and reports FAILED "duplicate address" without applying it when another host answers or probes for it. An agent without the capability is refused by the host for a bridge machine ("rebuild the system disk with a current agent"); a NAT machine on such an agent is simply not observed.

A disk with this agent is built and imported like any other, under a new id:

```sh
cargo build --release --locked -p nestlet-agent --target x86_64-unknown-linux-musl
tests/fixtures/system-disk/build.sh debian-13-genericcloud-amd64.qcow2 \
  target/x86_64-unknown-linux-musl/release/nestlet-agent /path/to/debian13-nestlet.v9.qcow2
# then SystemDiskStore::open(STORE)?.import_base("a1", "node", that file) in a scratch test
```

`lan-lab.sh` runs `lan-lab.mjs` in `unshare -Urn` with a disposable bridge `br0` (192.168.77.1/24, no uplink, `ip_forward=0`). The script starts its own `nestlet-host` (bridge `br0`, NAT offered), `dnsmasq` and a `tcpdump` on the bridge, and needs the environment of the real tests plus `NESTLET_SYSTEM_DISK_ID` set to the LAN-capable disk (`NESTLET_HOST_BIN` must be a current `nestlet-host`):

```sh
source /tmp/realenv2.sh; NESTLET_SYSTEM_DISK_ID=a1 tests/fixtures/system-disk/lan-lab.sh
```

It checks, against real guests: DHCP (address, gateway and DNS of the dnsmasq lease), a lease change (a second dnsmasq with another range replaces the first; the guest's rebind is NAKed and the next read returns the new address), the loss of an address, a start with no DHCP server (DEADLINE_EXCEEDED "network not configured: no lease" and no TAP or QEMU left), a static address (CONFIGURED with the requested address, gateway and DNS, and no DHCP frame from the machine's MAC on the bridge), duplicate addresses (another machine's DHCP address and an address only the bridge host answers for fail with "duplicate address", the same static address twice is refused by the host before any guest is involved, and the first machine is unaffected), inbound TCP from the bridge host and from a second machine with their own source addresses visible and with neither forwarding nor a firewall or NAT rule on the host, and a restart that re-applies the same MAC and configuration. It also prints what networkd itself does with a conflicting static address. It uses `unshare -Urn` and a rootless host only: no root, no uplink, nothing outside the namespace is touched. dnsmasq calls `setgroups` at start-up, which a rootless user namespace denies, so the script builds a one-function preload library that accepts the call; that needs a C compiler.

Verified on one host (Debian 13 `genericcloud`, systemd 257, dnsmasq 2.93, QEMU with KVM, 2026-12-15): all of the above passed (19 checks). Measured there: networkd does no conflict detection for a static address by default (the conflicting address stays configured); with `DuplicateAddressDetection=ipv4` in the `[Address]` section it applies the address and then drops it ("Dropping address ..., as an address conflict was detected"), which is why the agent probes before applying instead. A DHCP lease of the 2 minute minimum is renewed at the T2 rebind (about 105 s) when the server no longer knows the lease, so a replacement address showed on the read about 108 s after the server was swapped. Not covered: IPv6, a bridge with an uplink and a real LAN, other DHCP servers, a lease that expires without a rebind answer, conflicts that appear after the address was confirmed, and an agent that restarts (it forgets what it was asked to configure and reports "not configured" until the host asks again).
