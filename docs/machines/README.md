# Running machines

Operator and SDK guide for **machines**: VMs booted from sealed system disks (or local OCI images) and driven through `nestlet.machines.v1.MachinesService` with the [Go](../../sdks/go/README.md), [TypeScript](../../sdks/typescript/README.md) or [Python](../../sdks/python/README.md) SDK. It covers installing and configuring a host with a `system` section, who owns a machine, what is exposed to a network, which files hold secrets, how to go back, and what replaced the workspace service. It states only what the code or the repository's own docs show; anything else is marked `TO CONFIRM` with the file that was read.

[Runtime reference](../runtime/README.md) · [Conformance evidence](../runtime/conformance-evidence.md) · [API description](../../api/README.md)

**Status.** Experimental. Tested on Linux x86-64 with QEMU/KVM. The [macOS](../runtime/README.md#macos-host) and [Windows](../runtime/README.md#windows-host) hosts offer less and have each been tested on one machine. The TypeScript SDK is on npm as `nestlet`; the Go SDK is tagged `sdks/go/v<version>`; the Python SDK is on PyPI as `nestlet`; the Rust crates are unpublished. There is no security guarantee for untrusted workloads or untrusted local users. Measurements below were taken on one lab host and are not a service level.

## Installation

### Build the host

You need [Rust 1.99.1](../../rust-toolchain.toml), `protoc` 36.2 (or `PROTOC`) and the locked Cargo dependencies.

```sh
rustup run 1.99.1 cargo build --locked --release -p nestlet-runtime --bins
# target/release/nestletd (the host), target/release/nestlet (the CLI)
```

`nestletd [CONFIG.json]` takes at most one argument and needs no configuration: it serves `MachinesService` on one Unix socket (by default `$XDG_RUNTIME_DIR/nestlet/host.sock`), always with machines. This page describes that user host; a [system host](../runtime/README.md#system-host) (`nestletd --system`) runs as root for every local user, reads only `/etc/nestlet/host.json`, keeps its state in `/var/lib/nestlet/` and listens on `/run/nestlet/host.sock`. Without an argument it reads `NESTLET_CONFIG`, else `$XDG_CONFIG_HOME/nestlet/host.json`, else runs on the defaults below. Normally systemd starts it: `nestlet daemon install --user` installs a user socket unit on that path and the host adopts the socket on the first connection ([socket activation](../runtime/README.md#host-grpc-wire-contract)); the CLI never starts a host.

### Host prerequisites

| Needed | Used for | Where it is checked |
| --- | --- | --- |
| Linux x86-64, `/dev/kvm` accessible to the host user | QEMU/KVM guests; an Apple Silicon Mac runs image machines on VZ, with the limits in [macOS host](../runtime/README.md#macos-host); Windows x86-64 runs image machines on QEMU with the Windows Hypervisor Platform, with the limits in [Windows host](../runtime/README.md#windows-host) | QEMU, when a machine starts |
| `qemu-system-x86_64` and `qemu-img` on `PATH`, or `backend.qemu` / `backend.qemu_img` | boot, overlays, disk checks | `host.rs` (`tool`) |
| `mkfs.ext4` on `PATH`, `/usr/sbin` or `/sbin` | workspace disks and the build VM; `mkfs_ext4` is the workspace override | `build/stage.rs` |
| `debugfs` on `PATH` | builds and commit only | `build/stage.rs` |
| `passt` on `PATH`, `/usr/sbin` or `/sbin` (optional) | user-mode NAT (`Network.nat()`, `nestlet run --network`): one passt per NAT machine, started by the host; without it NAT is refused with `install the passt package`. `passt` is the override | `nestlet-vmm/src/qemu/passt.rs` |
| OVMF firmware: a code file and a variables template | UEFI boot of system disks; the template is copied per machine | searched in the distribution paths; `firmware` overrides |
| The guest assets: `kernel`, `initramfs.cpio.gz`, `boot.qcow2`, `blank.qcow2` and, on Linux and Windows, `qboot.rom` in `guest/<version>/` | the host's control guest | `$XDG_DATA_HOME/nestlet/guest/<version>/`, then `<binary dir>/../share/nestlet/guest/<version>/` |
| A writable state directory | system disks, volumes, images, snapshots, build cache and the image cache | `$XDG_STATE_HOME/nestlet/` (`store`, `cache_dir` override) |
| For bridge networking: an existing Linux bridge, `/dev/net/tun` and `CAP_NET_ADMIN` for the host process | per-machine TAP devices | `nestlet-vmm/src/tap.rs` |

Prerequisites this repository cannot provide (supply them yourself; the tests never download them):

- **A sealed system disk.** `tests/fixtures/system-disk/build.sh` seals a Debian 13 `genericcloud` image with the guest agent; it needs a static x86-64 `nestlet-agent` and the image you download ([recipe](../../crates/nestlet-runtime/tests/fixtures/system-disk/README.md)). **There is no CLI or RPC to import the first disk into the store.** The fixture README calls `SystemDiskStore::import_base(id, role, file)` from "a scratch test"; `grep` finds no other caller outside tests. Until a supported import path exists, an operator needs a Rust scratch program or a copied test to publish a base disk.
- **Guest assets** (kernel, initramfs, boot image, blank disk, qboot firmware) matching the host build, installed as `guest/<version>/{kernel,initramfs.cpio.gz,boot.qcow2,blank.qcow2,qboot.rom}` under `$XDG_DATA_HOME/nestlet/` (or `share/nestlet/` next to the binary; `nestlet daemon install` installs them, or `nestlet daemon install --assets DIR` from a local directory): the [control fixture](../../crates/nestlet-runtime/tests/fixtures/control/README.md) recipe, or your own with a v3 control agent. A mismatched agent cannot enable control with this host ([runtime reference](../runtime/README.md#host-grpc-wire-contract)).
- **A bridge** (`br0`) with a DHCP service or a free static range. The host never creates a bridge, assigns addresses or touches an uplink (`tap.rs`). Exclude static addresses from the DHCP pool; local checks cannot prove LAN uniqueness (`design.md`).
- **Registry access** (network, accounts, CA files) for pulls. A host with no `registries` setting pulls from Docker Hub anonymously; a `registries` list replaces that default and `[]` turns pulling off (see the tradeoff below the configuration table).
- **BuildKit disk** for builds: a generation sealed with `build-builder.sh`, which pins BuildKit and runc binaries you provide.

### Host configuration

The configuration is optional. When a file exists it is JSON, at most 64 KiB, and unknown fields are rejected (`deny_unknown_fields`); every field has a default, and the fields are the ones of the [runtime reference](../runtime/README.md#host-grpc-wire-contract), at the top level. `lease_ms` defaults to 3000; an explicit value must be 1,000-300,000. `max_records` and `max_active` no longer exist and are rejected, as are `assets`, `system` and `images` (see "Migration" below).

A complete file for an operator who wants a bridge and non-default limits (everything else keeps its default):

```json
{
  "bridges": ["br0"], "default_bridge": "br0", "max_machines": 4,
  "store": "/var/lib/nestlet/store"
}
```

Keys (all from `host_grpc.rs`, `struct Config`; every path absolute):

| Key | Meaning | Default and range |
| --- | --- | --- |
| `socket` | Where the host listens | `$XDG_RUNTIME_DIR/nestlet/host.sock`; ignored under `--managed` |
| `backend` | `{"kind": "qemu"}` (tool overrides `qemu`, `qemu_img`) or `{"kind": "vz", ...}` | QEMU from `PATH` |
| `store` | Root of system disks, volumes, images, snapshots and build files. Created with mode `0700` when new. | `$XDG_STATE_HOME/nestlet/store` |
| `cache_dir` | The shared guest image cache. Created `0700`; image preparation runs in its `.run` subdirectory, never in `TMPDIR`. | `$XDG_STATE_HOME/nestlet/cache` |
| `firmware.code`, `firmware.vars_template` | OVMF files; must exist | found in the distribution paths |
| `bridges` | The approved bridge names; unique interface names (1-15 characters) | none: no bridge machine can start |
| `default_bridge` | What a request without a bridge name attaches to; must be in `bridges` | none |
| `nat` | Allow user-mode NAT for machines that ask for it; `false` forbids it. Effective only when the backend provides it, which needs `passt` | `true` |
| `passt` | Path of `passt`; searched on `PATH`, `/usr/sbin` and `/sbin` when absent | absent |
| `max_machines` | Concurrent machines | 4; 1-64 |
| `max_archive_bytes` | Largest image archive `loadImage` accepts | 16 GiB (`images.rs`) |
| `registries` | Registries a pull may contact: `name`, `endpoint`, `insecure_http`, `ca_file`, `username`, `password_file`, `token_hosts` | absent: Docker Hub (`docker.io`, anonymous); a list replaces it; empty list: pulling is off |
| `build` | `disk_id`, `networks` (each also in `bridges`), `cache_bytes`, `max_context_bytes`, `output_bytes`, `cpus`, `memory_mib` | absent: builds off; 8 GiB cache, 256 MiB context, 4 GiB output, 2 CPUs, 2048 MiB |

**Old `system.store` layout.** The directory a former `system.store` named is the machine store itself: `Service::new(...)`, `VolumeStore::open` and `ImageCatalog::open` all received `store.root()`, and nothing else was ever stored elsewhere. Pointing the new `store` key at it (`"store": "<old system.store>"`) keeps every disk, volume, image and snapshot; no data migration exists or is needed. Without `store`, the host starts an empty store under `$XDG_STATE_HOME/nestlet/store`.

**Docker Hub by default.** Starting a machine from an image the catalog lacks (`image: 'alpine'`) pulls it first, so a host with no `registries` setting lets every process of the host's user make the host download and run public Docker Hub images (verified by digest, bounded by the pull limits). Set `registries` to the registries you trust, or `[]` to allow only loaded and built images. References normalize like Docker's: `alpine`, `alpine:latest` and `docker.io/library/alpine:latest` are one tag, listed as `alpine:latest`.

An explicit `socket` must be in a caller-owned `0700` directory: the host refuses a socket directory that is not owned by its user with mode `0700`, never replaces an existing socket and sets the socket to `0600`. The default socket's directory is created `0700`.

```sh
nestletd                       # defaults, or the optional host.json
nestletd /etc/nestlet/host.json
```

### Install the SDKs

**Go** (module `github.com/Luqueee/nestlet/sdks/go`, package `nestlet`; Go 1.26 per `go.mod`):

```sh
go get github.com/Luqueee/nestlet/sdks/go/src
```

Releases are tagged `sdks/go/v<version>` (the module lives in `sdks/go`); `@latest` resolves the newest tag. From a checkout, use a `replace` directive to `sdks/go`.

**TypeScript** (`nestlet`, ESM, Node 24): published on npm as `nestlet`. The old name `@nestlet/client` is deprecated ("renamed to nestlet") and stops at 0.3.0.

```sh
npm install nestlet
```

To test unreleased changes, pack a tarball from a checkout and install that:

```sh
cd sdks/typescript
npm ci --ignore-scripts && npm run verify && npm pack   # needs protoc 36.2 and cargo (generator check)
npm install /path/to/nestlet-*.tgz               # in the consumer
```

**Python** (`nestlet`, Python 3.11 or later): published on PyPI as `nestlet`, from 0.8.1.

```sh
pip install nestlet
```

To test unreleased changes, build the wheel from a checkout and install that. It has no engine, so it can only connect to a host:

```sh
cd sdks/python
uv build --wheel                       # writes dist/nestlet-<version>-py3-none-any.whl
pip install dist/nestlet-*.whl         # in the consumer
```

### Connect to a host, or use the embedded runtime

An operator-run host is used only when you name its socket (`/run/nestlet/host.sock` for a system host):

```go
client, err := nestlet.Dial("/run/user/1000/nestlet/host.sock")
```

```ts
const client = createNestletClient({ socketPath: '/run/user/1000/nestlet/host.sock' });
```

```python
client = nestlet.connect(socket_path="/run/user/1000/nestlet/host.sock")
```

With nothing configured, the client runs its own runtime inside your process, with the engine that comes with the SDK. It does not look for a host or for `nestletd`. Its images stay in `~/.local/state/nestlet/sdk` for later runs ([what stays on disk](../../sdks/typescript/README.md#what-stays-on-disk)):

```go
client, err := nestlet.Connect(ctx)
```

```ts
const client = createNestletClient();
```

```python
client = nestlet.connect()
```

The runtime starts on the first operation and reads no `host.json`. Its imported disks, memory snapshots and scratch files last until the client closes. Images and disk snapshots stay in the data directory (`$XDG_STATE_HOME/nestlet/sdk`, `dataDir`, `data_dir` in Python, or `NESTLET_DATA_DIR`) for later runs, and nothing is downloaded except the images you ask for. A missing engine artifact or an unusable `/dev/kvm` fails that first operation with an error that names it, never by falling back to a host. The [TypeScript](../../sdks/typescript/README.md), [Go](../../sdks/go/README.md) and [Python](../../sdks/python/README.md) READMEs list the requirements.

## Ownership

A machine belongs to whoever holds its **owner stream** open. The SDK opens `MachinesService.OwnMachine` for every machine it creates, forks or restores, keeps it open while the machine is stopped, and cancels it on destroy or client close. There is no renew call and no timer in the client.

| Event | What the host does |
| --- | --- |
| Machine created, forked or restored | Waits one grace for a first owner. An owner must attach right after the call. |
| Owner stream ends (caller cancelled, process killed, connection silent past the HTTP/2 keepalive) | Starts the grace again; after it and the next sweep the machine is reclaimed like `DeleteMachine`, running or stopped |
| A newer `OwnMachine` for the same id | Replaces the previous owner; its stream fails with `ABORTED` |
| Reclaim | Stops the VM first. Volumes, TAPs, addresses and disks are released only after the exit is confirmed. A termination that fails keeps them held, reports `CLEANUP_FAILED` and is retried after another grace |
| Reclaimed machine read afterwards | `GetMachine` / `open` report state `destroyed` (the owner stream sends it, then ends); calls on a handle fail with `MachineError` |

The grace is the host's `lease_ms` (1,000-300,000 ms). `NegotiateCapabilities` reports `machine_lease_ms` (`machineLeaseMs` in the SDKs): the most a machine outlives its owner, computed as two keepalive terms (`lease_ms / 2` each), the grace and one sweep (`min(lease_ms / 4, 250 ms)`) (`machines.rs`, `reclaim_bound`). With `lease_ms` 3000 that is 1500 + 1500 + 3000 + 250 = **6250 ms**.

**Measured on the lab host** (one machine, `lease_ms` 3000, one configuration, not a guarantee): after the owner process died, the machine was destroyed after 3115-3159 ms and its QEMU process was gone 3128-3175 ms. `[INFERENCE]` A killed process closes its socket at once, so the keepalive terms did not apply and the figures are the grace plus the sweep; a silent but connected peer would take up to the full bound.

### Detached machines

A machine created with ownership mode `DETACHED` (TypeScript `detached: true`; Go `OwnershipMode: OWNERSHIP_MODE_DETACHED` on the request) has no owner stream and no grace. The host keeps it until `DeleteMachine`. When the host stops, a detached machine booted from an image (no volumes, offline or on the NAT network) is **kept**: the host powers its guest off, leaves its disks in `<store>/machines/<id>/` and registers it in the store database. The next host lists it as `STOPPED` with the same ID, name, image and resources, `RestartMachine` boots it from its own disks (the files written in it are there; processes and memory are not) and `DeleteMachine` removes it. It is never started by itself, even if it was running, and a guest that does not power off in time is killed and its machine destroyed (the host then exits nonzero). A host that dies (SIGKILL, crash, OOM) loses the machines that were running and keeps the stopped ones. A detached machine that cannot be kept (a system disk, one with a volume, a bridge) is destroyed when the host stops, as before. Kept machines hold their own disks, so clearing the cache does not affect them; each costs its writable layers plus, when the cache is on another file system, one copy of its image disk, and nothing expires them. `OwnMachine` and `RenewMachineLease` on it are `FAILED_PRECONDITION`, `Machine.ownership_mode` reports `DETACHED`, and closing or abandoning the creator's handle leaves it running. It cannot be a lease at the same time.

### Observe, abandon, close

- `client.machines.open(id)` / `client.OpenMachine(ctx, id)` is a **read-only observer** (`GetMachine`): `id`, `name`, `state`, `mounts`, `ip`, `network`, `imageDigest`, `refresh()`, `workload()` and `spawn()` (a process in the machine), no `exec`, `stop`, `destroy`, `fork` or `seal`. It opens no owner stream, so dropping it or closing the client never changes the machine. An unknown or reclaimed id is `not-found`.
- `machine.abandon()` / `Machine.Abandon()` cancels the owner stream and removes the machine from what `Close` destroys. The host reclaims it within `machineLeaseMs`; it is not a hand-over. The SDKs offer no call to adopt an existing machine by id (none found in `sdks/*/src`); only the wire allows a second `OwnMachine`.
- **Closing the client** destroys every machine it still holds (Go waits up to 30 s for them). An embedded runtime is shut down after that; a host you connected to is never stopped. If release is unconfirmed, the error carries what you need to investigate; do not assume cleanup. A crash or `SIGKILL` of your process is covered by the host's reclaim above; a crash or forced stop of the **host** is not: `TO CONFIRM` what remains. `host_grpc.rs`, `bin/nestletd.rs` and `lifecycle.rs` have no signal handler or parent-death hook, so QEMU processes, TAPs and files under `<store>/run` may outlive a killed host (TAPs are not persistent and disappear with their descriptor; `tap.rs`).

### What is and is not enforced

The security boundary is the host's user and its socket. The host serves only a Unix socket (`serve_with_incoming(UnixListenerStream)`; the configuration has no TCP field). `bind` refuses a socket directory that is not a real directory owned by the host's effective user with mode exactly `0700`, then sets the socket to `0600`. The Go and TypeScript launchers verify the same modes after start. On top of the modes, the host reads the peer credentials (`SO_PEERCRED`) of every connection and closes any connection whose user is not its own before a request is read (`only_host_user` in `host_grpc.rs`); a peer whose credentials cannot be read is refused, root is not special, and each refusal is one line on the host's stderr with the peer's uid. This covers a mode relaxed after start and a descriptor handed to another user's process.

Beyond that, **there is no authorization between processes of the same user**. The handlers take a machine id (or a volume, snapshot or image name) and act; none checks who is asking (`machines.rs`: no peer credential or caller identity is read). Any process of the host's user that can connect to the socket can, for any machine id it knows: read it, `exec` and read or write files in it, stop, seal or destroy it, and call `OwnMachine`, which takes ownership from the current owner. Ids are random UUIDv4 from `/dev/urandom`, but `ListMachines` returns them, a machine's name resolves for `fork` and `snapshot` sources, and snapshots, volumes and images are addressed by name. Do not treat an id as a secret and do not share the socket with a less-trusted user. `design.md` of `design-typescript-machine-sdk` calls for authenticating socket access and binding handles to the owner; the code does not do that today. Handles only protect against stale references (a volume or snapshot deleted and recreated under a name is `not-found` for the old handle).

**TCP has no authentication.** The host never listens on TCP. The Go SDK's `DialTCP` connects without TLS or credentials, so it is only for a tunnel or forwarder the caller trusts; anyone who can reach the forwarded address controls every machine, and the host's peer check sees only the forwarder's user. Use `Dial` with the socket path.

## Explicit network exposure

A machine has **no network** unless its plan says so, and nothing a machine listens on is published to the host.

| Plan | What the host does | Who allows it |
| --- | --- | --- |
| none (default) | no NIC | nothing to approve |
| `Network.bridge(name).dhcp()` / `.static(...)` | one TAP per running machine, named `nst` + 8 hex digits, enslaved to the bridge and brought up; the guest holds an address on that bridge's network and is reachable from whatever the bridge connects. A static plan reserves the address on that bridge for the machine (another machine asking for it gets `address-in-use`) | only names in `system.bridges` (`bridge-not-approved` otherwise); an empty name uses `default_bridge` |
| `Network.nat()` | user-mode NAT through passt: the guest reaches the outside, nothing reaches it; the host's loopback (`localhost` services) is not mapped into the guest, but there is no egress or DNS policy, so it still reaches the host's own LAN addresses and the LAN | unless `"nat": false`, and when `passt` is installed (`negotiate().natNetwork`) |

- Plans are explicit: no fallback from one to another, no default addressing, and a fork never inherits its source's network. A restore has no network. An image machine accepts `nat` (its guest configures its own user-mode NIC; the host sends no `ConfigureLan` and waits for no address) but no bridge plan.
- A memory snapshot of a bridge or NAT machine is refused (`failed-precondition`), as is restarting a machine that had volumes.
- The host never creates a bridge, address or uplink; a TAP exists only while the host holds its descriptor, so a crash leaves none. A build may use a network only if it is in both `build.networks` and `bridges`; without one the build VM has none.
- After the guest agent confirms the configuration (`network_timeout_ms`, default 30 s) `machine.ip` / `machine.network` report the guest's own observation. A confirmed address is not service readiness.
- The only listening endpoint of the host is its Unix socket. A machine forward (`guest_tcp_port`) publishes one guest TCP port on `127.0.0.1` only, and `nestlet run --network` gives a machine `Network.nat()` with no forward (it needs `system.nat`). The SDKs include `DialTCP` in Go; the host never listens on TCP, so using it means you put your own forwarder in front of the socket, which removes the permission boundary above.
- Guest firewalls, VPNs and routes are the guest's. The agent controls the guest over virtio-serial, independent of the guest's network.

**Not verified.** NAT of an image machine has real-guest proof only through `nestlet run --network` (`real_qemu_native_cli`: DNS and HTTP from the guest to a listener on the host's own address, not its loopback; `real_qemu_nat_*`: no reach of the loopback, the forward, no passt left); NAT of a system disk has none. Bridge networking was exercised only by the manual `lan-lab.sh` in a rootless user and network namespace on a disposable bridge with no uplink (19 checks on one host). Not covered: IPv6, a bridge with an uplink or a real LAN, other DHCP servers and guest images, other distributions ([fixture README](../../crates/nestlet-runtime/tests/fixtures/system-disk/README.md#lan-networking)). The whole bridge path as run by `npm run test:real` has no proof.

## Sensitive artifacts

Treat everything under the store, the control socket and the host configuration as secret-bearing. Paths are relative to the store (`store`, default `$XDG_STATE_HOME/nestlet/store`; `/var/lib/nestlet/store` on a system host, where it holds the data of every user). "Mode" is what the code sets when it creates the file.

| Artifact | Where | Mode set by code | What it can hold | Remove with |
| --- | --- | --- | --- | --- |
| Control socket and its directory | `socket` | directory must already be `0700`; socket `0600`. A system host: directory `0755`, socket `0666` | full control of every machine of its user (see above); on a system host, every local user's machines, each user's own | stop the host, remove the directory (the launcher owns it) |
| Host configuration | where you put it; a system host reads only `/etc/nestlet/host.json` | not checked by a user host; a system host refuses a file that is not root's or that others can write; it is optional and the SDKs never write one | paths and registry user names, no passwords | delete the file |
| Sealed system disks | `disks/<id>.qcow2`, `disks/<id>.json`, `stages/<name>.<n>.json` | disk `0444`, manifest `0600`, directories `0700` | whatever the guest wrote before `seal`: users, keys, SSH host keys, machine id, data. The fixture clears machine id and SSH host keys before sealing; a disk sealed from a used machine does not | **no RPC** removes a disk. The library `SystemDiskStore::remove` refuses a disk with a child generation, a stage or a live machine; otherwise delete the files with the host stopped (`TO CONFIRM`: no other path, `system_disks.rs`) |
| Live machine files | `run/nestlet-<pid>-<n>/` (overlay, `vars.fd`, `control.sock`) | directory `0700`; `vars.fd` `0600` | the machine's disk and firmware state | `DeleteMachine`, owner loss, or the next host start (which empties `run/`) |
| Disk snapshots | `snapshots/<id>/disk.qcow2`, and `base.qcow2` for an image machine; their names are in `nestlet.db` | directory `0700` | whatever the guest wrote to its disk: credentials, keys, data. A machine started from one of a system disk gets a new `machine-id` and SSH host keys; one of an image keeps every file, including SSH host keys generated in it | `DeleteSnapshot`, by their owner only. They survive restarts, upgrades and image removal, and count toward no limit |
| Memory snapshots | `memory.img`, `vars.fd` under the host's directory in `run/` | directory `0700`, files `0600` | **guest RAM**: credentials, keys, tokens, anything in memory. A restore shares `machine-id`, SSH host keys, hostname, boot id and entropy with its source and with every other restore | `DeleteSnapshot` (restored machines keep running). Also emptied at the next host start, together with `captures/` |
| Frozen disk views | `captures/` | `0700` | a fork's or snapshot's disk at one instant | released with the last machine or snapshot that uses them; emptied at host start |
| Kept machines | `machines/<id>/` (instance directory with the overlays, `base-root` and `base-image` links, `.lock`) | directory `0700` | the machine's whole disk: everything its guest wrote | `DeleteMachine`, or delete the directory and the row with every host stopped |
| Volumes | A caller-supplied host directory or a uniquely named managed directory, reported by the host | managed directory `0700` | files shared with machines; survives machines and host restarts | `DeleteVolume` unregisters it and leaves the directory and contents untouched |
| Host database | `nestlet.db`, with `nestlet.db-wal` and `nestlet.db-shm` while a host runs | `0600` | the registry of volumes (name, ID, path, owner uid, creation time) and other host metadata. No guest data | stop every host that uses the store and delete the files; the directories stay, unregistered |
| Images | `images/layouts/<digest>/`, `tags.json`, `pins/` | `images/` `0700`, files `0600` | layers, which may carry secrets. A committed image contains the machine's root filesystem as it was, secrets included | `RemoveImage` (a tag removes the tag, a digest the content), `PruneImages` (untagged, unpinned images; also the build cache per the TypeScript README) |
| Saved image archives | the path you give `saveImage` | SDKs write `0600` beside the destination | the full image | delete the file |
| Build context and work | `build/work/<random>/`, `build/cache.img` | disk images `0600`; the work directories are created with the process umask (`TO CONFIRM`, `build/stage.rs:23`), so rely on a `0700` store | the whole context, step output, `ENV` values, files copied in. Errors and `error.detail` carry unsanitized build output (up to 64 KiB) | work files go at the end of the build and are swept at host start; the cache persists until `PruneImages` |
| Registry credentials | the file named by `registries[].password_file` | the host **refuses** a file readable by group or others (`mode & 0o077`) | a password or token. The host reads it at pull time, sends it only to the registry and its `token_hosts`, never across a redirect, and never returns it to an SDK | rotate or delete the file; the policy holds only its path |
| Command output, file transfers | memory of the host and SDK | none written by the host | anything a command prints or a file holds. Output beyond `maxOutputBytes` is dropped | n/a |
| QEMU stderr and guest console | memory, quoted in some errors | none written by the host | `TO CONFIRM`: how much of it reaches an error text (`nestlet-vmm/src/diagnostics.rs`) | n/a |

What to do:

1. Keep the store, socket directory and host configuration under a dedicated user and a filesystem you trust. The store code does no encryption of its own (none found in `system_disks.rs`, `volumes.rs`, `images.rs`).
2. Do not share snapshots, memory files or sealed disks; do not copy them between hosts. A snapshot is not a portable image. A memory snapshot is refused on a host whose QEMU version, CPU or machine type changed.
3. Before `seal`, `commit` or `snapshot`, remove credentials from the guest or accept that they persist. Regenerate shared identity yourself after a restore (`restored.sharedIdentity`). A fork's child regenerates `machine-id` and SSH host keys before it first uses a network.
4. On teardown: destroy machines, `DeleteSnapshot`, `DeleteVolume`, `RemoveImage` and `PruneImages`, then delete retired disk generations by hand. Then check that `run/`, `snapshots/` (its `.staging` directory stays), `captures/` and `build/work/` are empty.
5. Registry password files must be `0600` and owned by the host user.

## Rollback

Plan for rollback before you enable machines: **nothing is deleted automatically** (`design.md`).

| Goal | How | Not reversible |
| --- | --- | --- |
| Stop using machines | Destroy each machine (`destroy()` / `Destroy`), or close the owner and wait `machineLeaseMs`; remove snapshots, then volumes (after the machine is stopped), then images | a destroyed machine's overlay (writes since the sealed disk) is discarded; a removed snapshot is gone; disk snapshots and volume directories remain |
| Turn machines off on a host | stop the host: the machine service is always on and has no switch. The store stays on disk untouched | restarting the host empties `run/` and `captures/`, so memory snapshots and machines that cannot be kept do not survive it; disk snapshots do, and kept detached machines come back stopped |
| Go back to an earlier system disk | `seal` never changes the disk it came from; it publishes a new immutable generation whose parent is the old one, and never overwrites an id. Start from the earlier id (`openDisk(id)`, or `disk.parentId`) | a generation cannot be removed while a child, a stage or a running machine uses it; a force-stopped disk is never sealed |
| Go back to an earlier stage | `stages/<name>.<generation>.json` are kept; the library `SystemDiskStore::stage(name, Some(generation))` selects one. `TO CONFIRM`: no RPC or SDK call exposes stages (`api/nestlet/machines/v1/machines.proto`) | n/a |
| Remove everything | stop the host, delete the store (`store`, default `$XDG_STATE_HOME/nestlet/store`) and the cache | everything in those paths, including any managed volume directories there; external directories are separate |

### Zero-config host: migration and rollback

Migration from a `host.json` of an earlier release (`assets`, `system`):

| Old | New |
| --- | --- |
| `assets.kernel`, `initramfs`, `boot_image`, `blank_disk` | delete; lay the files out as `$XDG_DATA_HOME/nestlet/guest/<version>/{kernel,initramfs.cpio.gz,boot.qcow2,blank.qcow2,qboot.rom}` (`nestlet daemon install` does it) |
| `assets.cache_dir`, `assets.mkfs_ext4` | top-level `cache_dir`, `mkfs_ext4` |
| `system: { ... }` | the same keys at the top level: `store`, `firmware`, `bridges`, `default_bridge`, `nat`, `max_machines`, `max_archive_bytes`, `registries`, `build`, `faults` |
| `backend` | optional; default QEMU |

The host fails on `assets` or `system` with the replacement named. A store at the old `system.store` is the machine store: set `store` to it and nothing moves. SDK callers delete their `host` option (TypeScript) or `Launch(HostConfig)` (Go: `Connect(ctx)`).

Rollback: older binaries read the old `host.json` (reinstall the previous host together with its SDK versions: `nestlet@0.3.0` and the previous Go module); the new guest assets under `guest/<version>/` and the state under `$XDG_STATE_HOME/nestlet/` are inert for them, and an old host keeps using its `system.store`. To remove the user service: `systemctl --user disable --now nestletd.socket nestletd.service`, then delete `nestletd.socket` and `nestletd.service` from `$XDG_CONFIG_HOME/systemd/user/` and run `systemctl --user daemon-reload`.

### API compatibility

The wire API was renamed. A client and a host must come from the same side of the change:

- The only service is `nestlet.machines.v1.MachinesService`. The old paths `/nestlet.machines.v1.Machines/*` and every path of `nestlet.host.v1.WorkspacesService` are **gone**, not aliased, and methods were renamed (`Start` became `CreateMachine`, `Inspect` `GetMachine`, `Destroy` `DeleteMachine`, `Negotiate` `NegotiateCapabilities`, `ReadFile` / `WriteFile` `DownloadMachineFile` / `UploadMachineFile`, `CommitMachine` `PublishMachineImage`; [API names](../../api/README.md#names)). SDK public names are unchanged.
- Instants are `google.protobuf.Timestamp` (for example `observe_time`; the old `observed_unix_ms` is reserved).
- List calls (`ListImages`, `ListMachines`) are paged with `page_size` and `next_page_token`; the SDKs follow the tokens. A raw gRPC client that read one reply as the whole list sees only the first page.
- `buf breaking` accepted these changes through `Breaking-API:` commit trailers ([API compatibility](../../api/README.md#wire-compatibility)).

So a client pinned to an older build **must be rolled back together with the host**: an older client calls paths a new host no longer serves, and a new client calls paths an older host does not have. Roll the host back with its matching guest assets (kernel, initramfs, boot image, agent) as the [runtime reference](../runtime/README.md#host-grpc-wire-contract) requires, and drain active machines first. A system disk sealed with an older agent cannot be snapshotted (`failed-precondition`) and one without the LAN-capable agent cannot get a bridge network; rebuild the disk, do not edit a sealed one. A host that lacks an operation the client uses rejects it (`UnsupportedHostError`, `failed-precondition`, `unsupported-capability`); check `negotiate()` first.

The owner confirmed on 2026-12-18 that there are no external users of the Nestlet API or of Tinfra.

## The removed workspace service

`nestlet.host.v1.WorkspacesService` (`CreateWorkspace`, `GetWorkspace`, `RenewWorkspace`, `ReleaseWorkspace`, `AttachWorkspace`, `ListWorkspaces`), the TypeScript `client.acquire` and the host fields `max_records` and `max_active` were removed. The owner approved this breaking change on 2026-12-18 and confirmed there are no external users of the Nestlet API or of Tinfra. `nestlet run` and `nestlet ps` already use machines. The old behavior maps as follows:

| Workspace | Machine |
| --- | --- |
| `imageId` from the host's `images` map | an image of the machine catalog (`builder().image(...)`, pulled when missing); the `images` map and `configured_image_id` were removed |
| `acquire({ imageId, argv, env, guestTcpPort })` | `CreateMachine`, then `StartMachineWorkload` (`image_default` or `argv`); a forwarded guest TCP port is `guest_tcp_port` and needs `nat` and the `tcp_forward` capability |
| `RenewWorkspace` on a timer; `release()` | the owner stream (no renew call); `destroy()`, `await using`; owner loss reclaims the machine within `machineLeaseMs` |
| `lease.ready()` | `machine.forward` (a loopback endpoint) or `machine.ip`; you probe the service |
| `AttachWorkspace`: stdin, PTY, resize, streamed output | `RunMachineProcess`, with `env`, `cwd`, `user` and `image_default` (the image's command, with an empty `argv`) |
| `ListWorkspaces` | `ListMachines` |
| `lease_ms` bounds the lease | `lease_ms` is the grace a machine without an owner gets |
| `max_active`, `max_records` | `max_machines` (default 4) |

TypeScript, before and after:

```ts
// before (nestlet 0.2.0)
const lease = await client.acquire({ imageId: 'http', argv: ['/workload', 'serve-http'], guestTcpPort: 8080 });
const { host, port } = await lease.ready();
await lease.release();

// after
import { Machine, Network } from 'nestlet';
await using machine = await Machine.start({ image: 'http:latest' }, { network: Network.nat(), forward: 8080 });
const server = await machine.spawn(['/workload', 'serve-http']);
console.log(machine.forward); // probe the application; the forward does not prove readiness
```

Rollback: reinstall the previous host binary and package (`nestlet@0.2.0`) together.

## Image machines: image source, network and protocol rules

How the convergence resolved the points of task 1.3, checked against the code. Paths are under `crates/nestlet-runtime/src`.

**One image source.** `CreateMachine` takes exactly one of a sealed disk (`disk_id`) and a catalog image (`image`), refused with `INVALID_ARGUMENT` before anything is created otherwise. The host `images` map and `configured_image_id` (field 13, now `reserved`) are gone: the catalog (filled by pull, `LoadImage` or build) is the only image source. A reference that is not in the catalog is pulled first under the registry policy (`host_grpc/machines/images.rs`, `ensure_image`); one already present is used as is. The imported image cannot be removed while a machine pins it; the machine holds a shared lock on the digest for as long as it exists (`images.rs`). The image's command is read from the catalog config by `StartMachineWorkload(image_default)`; `ProcessStart.image_default` of `RunMachineProcess` resolves it the same way (`process::image_default_argv`), and `nestlet run IMAGE` without a command sends it; the SDKs send it as `imageDefault` of `spawn` / `ImageDefault` of `Spawn`.

**Migration.** A `host.json` with an `images` key fails to load: ``removed field `images`: use the image catalog; `nestlet run <ref>` or `builder().image(ref)` pull an image, `loadImage` loads an archive``. A client that sent `configured_image_id` now sends `image: { reference }`; the reserved field is ignored on the wire and the request fails the one-source check. A layout that was served from a local directory is imported once with `loadImage` (tar the layout) and then started by its tag. `default_image` and `default_shell` fail to load too: bare `nestlet run` is `alpine` and `/bin/sh`, and anything else is passed on the command line (`nestlet run -it debian /bin/bash`).

**Network.**

| Machine | `nat` | bridge plan | volumes | forwarded port |
| --- | --- | --- | --- | --- |
| image | yes unless `"nat": false`, with passt; the guest configures itself | no | yes | `guest_tcp_port` with `nat` and `tcp_forward` |
| system disk | yes | yes, only approved bridges, DHCP or static, confirmed by the guest within `network_timeout_ms` | yes | with `nat` |

Refusals: `unsupported-for-image-machines` (a bridge on an image machine), `network-unavailable` ("nat network is not available" without `system.nat`), `bridge-not-approved`. `NegotiateCapabilities` reports `nat_network`, `tcp_forward`, `bridge_network`, `bridges`, `default_bridge`, `machine_process` and `machine_lease_ms`; the CLI refuses `--network` unless `nat_network` is set. The loopback port of a forward is reserved without atomicity.

**Limits.** Process requests: at most 1024 arguments and environment entries, 16384 bytes per string, 256 bytes of user, 65536 bytes per request, absolute `cwd`, unique environment keys; stdin frames of 8 KiB and 1 MiB in total, a queue of 4; 10 s for the first message. Pages: 100 by default, 1000 at most; a malformed or foreign token is `INVALID_ARGUMENT`. Retained finished machines: 1024 per host session. Start timeout 120 s (at most 600 s), network 30 s, exec 60 s. `max_machines` 1 to 64, `lease_ms` 1000 to 300000.

**Authorization.** A user host accepts only its own user. A system host identifies each connection by its peer UID and separates users' resources. Processes with the same UID are not separated.

**Errors.** Every failure carries an `ErrorInfo` with domain `nestlet.dev` and a reason from `api/nestlet/machines/v1/errors.proto`; a status without its own reason gets the generic one. Guest refusals map to `INVALID_ARGUMENT`, `RESOURCE_EXHAUSTED`, `DEADLINE_EXCEEDED`, `UNSUPPORTED_CAPABILITY` (metadata `capability`) and otherwise `UNAVAILABLE`. A workload takes a UUID `request_id`; `image_default` and `argv` are exclusive (`INVALID_ARGUMENT`), for a workload and for a process start; the image default of a system-disk machine is `FAILED_PRECONDITION` (`UNSUPPORTED_FOR_IMAGE_MACHINES`), as is an image without a valid nonempty command; replaying a `request_id` with other input is `ALREADY_EXISTS`.

**Cancellation and reconnection.** Cancelling a `RunMachineProcess` stream ends its process. Stop, delete and lease expiry end every process before the guest is released (`ABORTED`, "the machine is stopping"). Losing the caller of `StartMachineWorkload` does not stop the workload; the same request replays to the same result. A new `OwnMachine` replaces the previous owner stream, which fails with `ABORTED`. In `LEASE` ownership the TTL starts when the machine is running; `RenewMachineLease`, expiry and release are serialized, and an expired lease is not revived. Results live as long as the host session.

## Where this was checked

`crates/nestlet-runtime/src/host_grpc.rs` (configuration), `host_grpc/machines.rs` (owner, grace, identity), `host_grpc/machines/snapshots.rs`, `system_disks.rs`, `volumes.rs`, `images.rs`, `captures.rs`, `build/`, `registry/policy.rs`, `lifecycle.rs`, `crates/nestlet-vmm/src/tap.rs`, `api/nestlet/machines/v1/*.proto`, `sdks/go/src/host.go`, `sdks/typescript/src/host/`, `sdks/python/src/nestlet/_host.py`, and the READMEs of the runtime, the API and the SDKs. Evidence for each capability is tabulated in the [conformance evidence](../runtime/conformance-evidence.md).
