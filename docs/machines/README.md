# Running machines

Operator and SDK guide for **machines**: VMs booted from sealed system disks (or local OCI images) and driven through `nestlet.machines.v1.MachinesService` with the [Go](../../sdks/go/README.md) or [TypeScript](../../sdks/typescript/README.md) SDK. It covers installing and configuring a host with a `system` section, who owns a machine, what is exposed to a network, which files hold secrets, how to go back, and how to move from workspace leases. It states only what the code or the repository's own docs show; anything else is marked `TO CONFIRM` with the file that was read.

[Runtime reference](../runtime/README.md) · [Conformance evidence](../runtime/conformance-evidence.md) · [API description](../../api/README.md)

**Status.** Experimental. Tested on Linux x86-64 with QEMU/KVM only. The Rust crates and the TypeScript package are unpublished. There is no security guarantee for untrusted workloads or untrusted local users. Measurements below were taken on one lab host and are not a service level.

## Installation

### Build the host

You need [Rust 1.99.1](../../rust-toolchain.toml), `protoc` 36.2 (or `PROTOC`) and the locked Cargo dependencies.

```sh
rustup run 1.99.1 cargo build --locked --release -p nestlet-runtime --bins
# target/release/nestlet-host (the host), target/release/nestlet (the workspace CLI)
```

`nestlet-host CONFIG.json` takes exactly one argument. It serves both services on one Unix socket: `WorkspacesService` always, `MachinesService` only with a `system` section (without it every machine call is `UNIMPLEMENTED`; the TypeScript SDK reports `UnsupportedHostError`).

### Host prerequisites

| Needed | Used for | Where it is checked |
| --- | --- | --- |
| Linux x86-64, `/dev/kvm` accessible to the host user | QEMU/KVM guests; `system` needs the QEMU backend (`{"kind": "vz"}` is refused) | `host_grpc.rs` (`Config::load`) |
| `qemu-system-x86_64` and `qemu-img` on `PATH`, or `backend.qemu` / `backend.qemu_img` | boot, overlays, disk checks | `host.rs` (`tool`) |
| `mkfs.ext4` on `PATH` | volumes and the build VM. `assets.mkfs_ext4` is the workspace override; `volumes.rs` runs the bare name `mkfs.ext4` (`TO CONFIRM`: that the override does not reach volumes, `volumes.rs:221`) | `volumes.rs`, `build/stage.rs` |
| `debugfs` on `PATH` | builds and commit only | `build/stage.rs` |
| OVMF firmware: a code file and a variables template | UEFI boot of system disks; the template is copied per machine | `system.firmware` |
| A kernel, an initramfs, a boot image, a blank disk and a cache directory | the host's control guest, also for workspaces | `assets` |
| A writable store directory | system disks, volumes, images, snapshots, build cache | `system.store` |
| For bridge networking: an existing Linux bridge, `/dev/net/tun` and `CAP_NET_ADMIN` for the host process | per-machine TAP devices | `nestlet-vmm/src/tap.rs` |

Prerequisites this repository cannot provide (supply them yourself; the tests never download them):

- **A sealed system disk.** `tests/fixtures/system-disk/build.sh` seals a Debian 13 `genericcloud` image with the guest agent; it needs a static x86-64 `nestlet-agent` and the image you download ([recipe](../../crates/nestlet-runtime/tests/fixtures/system-disk/README.md)). **There is no CLI or RPC to import the first disk into the store.** The fixture README calls `SystemDiskStore::import_base(id, role, file)` from "a scratch test"; `grep` finds no other caller outside tests. Until a supported import path exists, an operator needs a Rust scratch program or a copied test to publish a base disk.
- **Guest assets** (kernel, initramfs, boot image, blank disk) matching the host build: the [control fixture](../../crates/nestlet-runtime/tests/fixtures/control/README.md) recipe, or your own with a v3 control agent. A mismatched agent cannot enable control with this host ([runtime reference](../runtime/README.md#host-grpc-wire-contract)).
- **A bridge** (`br0`) with a DHCP service or a free static range. The host never creates a bridge, assigns addresses or touches an uplink (`tap.rs`). Exclude static addresses from the DHCP pool; local checks cannot prove LAN uniqueness (`design.md`).
- **Registry access** (network, accounts, CA files) if you want `pullImage`. Nothing is pulled unless `system.registries` lists the registry.
- **BuildKit disk** for builds: a generation sealed with `build-builder.sh`, which pins BuildKit and runc binaries you provide.

### Host configuration

The configuration is JSON, at most 64 KiB, and unknown fields are rejected (`deny_unknown_fields`). Top-level keys are the ones in the [runtime reference](../runtime/README.md#host-grpc-wire-contract) plus `system`. Note that `images` must be a non-empty map of existing absolute directories, even on a host that serves only machines (leaving it out reports the same catalog error). `lease_ms`, `max_records` and `max_active` are optional and default to 3000, 128 and 16; explicit values keep their ranges (1,000-300,000, 1-1,024 and 1-64 no greater than `max_records`).

```json
{
  "socket": "/run/user/1000/nestlet/host.sock",
  "assets": { "kernel": "/opt/nestlet/vmlinuz", "initramfs": "/opt/nestlet/initramfs.img",
              "boot_image": "/opt/nestlet/boot.qcow2", "blank_disk": "/opt/nestlet/blank.img",
              "cache_dir": "/var/lib/nestlet/cache" },
  "backend": { "kind": "qemu" },
  "images": { "unused": "/opt/nestlet/oci/placeholder" },
  "system": {
    "store": "/var/lib/nestlet/store",
    "firmware": { "code": "/usr/share/OVMF/OVMF_CODE.fd", "vars_template": "/usr/share/OVMF/OVMF_VARS.fd" },
    "bridges": ["br0"], "default_bridge": "br0", "nat": false, "max_machines": 4
  }
}
```

`system` keys (all from `host_grpc.rs`, `struct System`; every path absolute):

| Key | Meaning | Default and range |
| --- | --- | --- |
| `store` | Root of system disks, volumes, images, snapshots and build files. Created with mode `0700` when new. | required |
| `firmware.code`, `firmware.vars_template` | OVMF files; must exist | required |
| `bridges` | The approved bridge names; unique interface names (1-15 characters) | none: no bridge machine can start |
| `default_bridge` | What a request without a bridge name attaches to; must be in `bridges` | none |
| `nat` | Offer user-mode NAT; effective only when the backend provides it | `false` |
| `max_machines` | Concurrent machines | 4; 1-64 |
| `max_volume_bytes`, `volume_quota_bytes` | Largest volume; sum of all volumes | 64 GiB; 256 GiB (`volumes.rs`) |
| `max_archive_bytes` | Largest image archive `loadImage` accepts | 16 GiB (`images.rs`) |
| `registries` | Registries a pull may contact: `name`, `endpoint`, `insecure_http`, `ca_file`, `username`, `password_file`, `token_hosts` | empty: pulling is off |
| `build` | `disk_id`, `networks` (each also in `bridges`), `cache_bytes`, `max_context_bytes`, `output_bytes`, `cpus`, `memory_mib` | absent: builds off; 8 GiB cache, 256 MiB context, 4 GiB output, 2 CPUs, 2048 MiB |

Start it in a caller-owned `0700` directory: the host refuses a socket directory that is not owned by its user with mode `0700`, never replaces an existing socket and sets the socket to `0600`.

```sh
nestlet-host /etc/nestlet/host.json
```

### Install the SDKs

**Go** (module `github.com/Luqueee/nestlet/sdks/go`, package `nestlet`; Go 1.26 per `go.mod`):

```sh
go get github.com/Luqueee/nestlet/sdks/go/src
```

`TO CONFIRM`: that this path resolves from a public proxy (the repository's visibility and tags are not checked here, `sdks/go/go.mod`). From a checkout, use a `replace` directive to `sdks/go`.

**TypeScript** (`@nestlet/client`, ESM, Node 24): the package is not published and its name is not settled (`sdks/typescript/README.md`). Build a tarball and install that:

```sh
cd sdks/typescript
npm ci --ignore-scripts && npm run verify && npm pack   # needs protoc 36.2 and cargo (generator check)
npm install /path/to/nestlet-client-*.tgz               # in the consumer
```

### Connect to a host, or launch one

An existing host (the usual case for an operator-run host):

```go
client, err := nestlet.Dial("/run/user/1000/nestlet/host.sock")
```

```ts
const client = createNestletClient({ socketPath: '/run/user/1000/nestlet/host.sock' });
```

A private host owned by the program, in a fresh temporary directory (`0700`, config `0600`, socket `0600`, checked after start; `Close` stops the host):

```go
client, err := nestlet.Launch(ctx, nestlet.HostConfig{
	Executable: "/opt/nestlet/nestlet-host",
	Assets: nestlet.HostAssets{Kernel: "/opt/nestlet/vmlinuz", Initramfs: "/opt/nestlet/initramfs.img",
		BootImage: "/opt/nestlet/boot.qcow2", BlankDisk: "/opt/nestlet/blank.img", CacheDir: "/var/lib/nestlet/cache"},
	Backend: nestlet.HostBackend{"kind": "qemu"},
	Images:  map[string]string{"unused": "/opt/nestlet/oci/placeholder"},
	System: map[string]any{
		"store":    "/var/lib/nestlet/store",
		"firmware": map[string]string{"code": "/usr/share/OVMF/OVMF_CODE.fd", "vars_template": "/usr/share/OVMF/OVMF_VARS.fd"},
		"bridges":  []string{"br0"},
	},
})
```

```ts
const client = createNestletClient({
  host: {
    executable: '/opt/nestlet/nestlet-host',
    assets: { kernel: '/opt/nestlet/vmlinuz', initramfs: '/opt/nestlet/initramfs.img',
              bootImage: '/opt/nestlet/boot.qcow2', blankDisk: '/opt/nestlet/blank.img', cacheDir: '/var/lib/nestlet/cache' },
    backend: { kind: 'qemu' },
    images: { unused: '/opt/nestlet/oci/placeholder' },
    system: { store: '/var/lib/nestlet/store',
              firmware: { code: '/usr/share/OVMF/OVMF_CODE.fd', varsTemplate: '/usr/share/OVMF/OVMF_VARS.fd' },
              bridges: ['br0'], maxMachines: 4 },
  },
});
```

Differences to know:

- **Go** passes `System` through as given, so any key of the table works (`nat`, `default_bridge`, volume limits). `LeaseMs`, `MaxRecords` and `MaxActive` are sent only when non-zero; the host then defaults them to 3000, 128 and 16. `Images` must still name at least one catalog.
- **TypeScript** maps `store`, `firmware`, `bridges`, `defaultBridge` (must be in `bridges`), `nat`, `maxMachines`, `maxVolumeBytes`, `volumeQuotaBytes`, `maxArchiveBytes`, `build` and `registries` under `host.system`, and `leaseMs`, `maxRecords` and `maxActive` under `host`. Absent options are not written, so the host defaults apply (`src/host/startup.ts`).
- Both launchers use a directory under `TMPDIR`; keep the path short (Unix socket paths are limited to about 100 bytes).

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

### Observe, abandon, close

- `client.machines.open(id)` / `client.OpenMachine(ctx, id)` is a **read-only observer** (`GetMachine`): `id`, `name`, `state`, `mounts`, `ip`, `network`, `imageDigest` and `refresh()`, no `exec`, `stop`, `destroy`, `fork` or `seal`. It opens no owner stream, so dropping it or closing the client never changes the machine. An unknown or reclaimed id is `not-found`.
- `machine.abandon()` / `Machine.Abandon()` cancels the owner stream and removes the machine from what `Close` destroys. The host reclaims it within `machineLeaseMs`; it is not a hand-over. The SDKs offer no call to adopt an existing machine by id (none found in `sdks/*/src`); only the wire allows a second `OwnMachine`.
- **Closing the client** destroys every machine it still holds (Go waits up to 30 s for them). A private host is stopped after that; a borrowed host is never stopped. If release is unconfirmed, the error carries what you need to investigate; do not assume cleanup. A crash or `SIGKILL` of your process is covered by the host's reclaim above; a crash or forced stop of the **host** is not: `TO CONFIRM` what remains. `host_grpc.rs`, `bin/nestlet-host.rs` and `lifecycle.rs` have no signal handler or parent-death hook, so QEMU processes, TAPs and files under `<store>/run` may outlive a killed host (TAPs are not persistent and disappear with their descriptor; `tap.rs`).

### What is and is not enforced

The security boundary is the host's user and its socket. The host serves only a Unix socket (`serve_with_incoming(UnixListenerStream)`; the configuration has no TCP field). `bind` refuses a socket directory that is not a real directory owned by the host's effective user with mode exactly `0700`, then sets the socket to `0600`. The Go and TypeScript launchers verify the same modes after start. On top of the modes, the host reads the peer credentials (`SO_PEERCRED`) of every connection and closes any connection whose user is not its own before a request is read (`only_host_user` in `host_grpc.rs`); a peer whose credentials cannot be read is refused, root is not special, and each refusal is one line on the host's stderr with the peer's uid. This covers a mode relaxed after start and a descriptor handed to another user's process.

Beyond that, **there is no authorization between processes of the same user**. The handlers take a machine id (or a volume, snapshot or image name) and act; none checks who is asking (`machines.rs`: no peer credential or caller identity is read). Any process of the host's user that can connect to the socket can, for any machine id it knows: read it, `exec` and read or write files in it, stop, seal or destroy it, and call `OwnMachine`, which takes ownership from the current owner. Ids are random UUIDv4 from `/dev/urandom` and there is no list-machines call, but a machine's name resolves for `fork` and `snapshot` sources, and snapshots, volumes and images are addressed by name. Do not treat an id as a secret and do not share the socket with a less-trusted user. `design.md` of `design-typescript-machine-sdk` calls for authenticating socket access and binding handles to the owner; the code does not do that today. Handles only protect against stale references (a volume or snapshot deleted and recreated under a name is `not-found` for the old handle).

**TCP has no authentication.** The host never listens on TCP. The Go SDK's `DialTCP` connects without TLS or credentials, so it is only for a tunnel or forwarder the caller trusts; anyone who can reach the forwarded address controls every machine, and the host's peer check sees only the forwarder's user. Use `Dial` with the socket path.

## Explicit network exposure

A machine has **no network** unless its plan says so, and nothing a machine listens on is published to the host.

| Plan | What the host does | Who allows it |
| --- | --- | --- |
| none (default) | no NIC | nothing to approve |
| `Network.bridge(name).dhcp()` / `.static(...)` | one TAP per running machine, named `nst` + 8 hex digits, enslaved to the bridge and brought up; the guest holds an address on that bridge's network and is reachable from whatever the bridge connects. A static plan reserves the address on that bridge for the machine (another machine asking for it gets `address-in-use`) | only names in `system.bridges` (`bridge-not-approved` otherwise); an empty name uses `default_bridge` |
| `Network.nat()` | user-mode NAT: the guest reaches the outside, nothing reaches it; there is no egress or DNS policy, so it may reach host and LAN services | only when `system.nat` is true and the backend offers it (`negotiate().natNetwork`) |

- Plans are explicit: no fallback from one to another, no default addressing, and a fork never inherits its source's network. A restore has no network. An image machine accepts `nat` (its guest configures its own user-mode NIC; the host sends no `ConfigureLan` and waits for no address) but no bridge plan and no volumes (`unsupported-for-image-machines`).
- A snapshot of a bridge or NAT machine is refused (`failed-precondition`), as is restarting a machine that had volumes.
- The host never creates a bridge, address or uplink; a TAP exists only while the host holds its descriptor, so a crash leaves none. A build may use a network only if it is in both `build.networks` and `bridges`; without one the build VM has none.
- After the guest agent confirms the configuration (`network_timeout_ms`, default 30 s) `machine.ip` / `machine.network` report the guest's own observation. A confirmed address is not service readiness.
- The only listening endpoint of the host is its Unix socket. Workspaces are separate: a lease forwards one guest TCP port to `127.0.0.1` only, and `nestlet run --network` gives a machine `Network.nat()` with no forward (it needs `system.nat`). The SDKs include `DialTCP` in Go; the host never listens on TCP, so using it means you put your own forwarder in front of the socket, which removes the permission boundary above.
- Guest firewalls, VPNs and routes are the guest's. The agent controls the guest over virtio-serial, independent of the guest's network.

**Not verified.** NAT of an image machine has real-guest proof only through `nestlet run --network` (`real_qemu_native_cli`: DNS and HTTP from the guest to a listener on the host); NAT of a system disk has none. Bridge networking was exercised only by the manual `lan-lab.sh` in a rootless user and network namespace on a disposable bridge with no uplink (19 checks on one host). Not covered: IPv6, a bridge with an uplink or a real LAN, other DHCP servers and guest images, other distributions ([fixture README](../../crates/nestlet-runtime/tests/fixtures/system-disk/README.md#lan-networking)). The whole bridge path as run by `npm run test:real` has no proof.

## Sensitive artifacts

Treat everything under the store, the control socket and the host configuration as secret-bearing. Paths are relative to `system.store`. "Mode" is what the code sets when it creates the file.

| Artifact | Where | Mode set by code | What it can hold | Remove with |
| --- | --- | --- | --- | --- |
| Control socket and its directory | `socket` | directory must already be `0700`; socket `0600` | full control of every machine (see above) | stop the host, remove the directory (the launcher owns it) |
| Host configuration | where you put it | not checked by the host. Launchers write `host.json` `0600` in a `0700` directory | paths and registry user names, no passwords | delete the file |
| Sealed system disks | `disks/<id>.qcow2`, `disks/<id>.json`, `stages/<name>.<n>.json` | disk `0444`, manifest `0600`, directories `0700` | whatever the guest wrote before `seal`: users, keys, SSH host keys, machine id, data. The fixture clears machine id and SSH host keys before sealing; a disk sealed from a used machine does not | **no RPC** removes a disk. The library `SystemDiskStore::remove` refuses a disk with a child generation, a stage or a live machine; otherwise delete the files with the host stopped (`TO CONFIRM`: no other path, `system_disks.rs`) |
| Live machine files | `run/nestlet-<pid>-<n>/` (overlay, `vars.fd`, `control.sock`) | directory `0700`; `vars.fd` `0600` | the machine's disk and firmware state | `DeleteMachine`, owner loss, or the next host start (which empties `run/`) |
| Snapshots | `snapshots/<name>/memory.img`, `vars.fd` | directory `0700`, files `0600` | **guest RAM**: credentials, keys, tokens, anything in memory. A restore shares `machine-id`, SSH host keys, hostname, boot id and entropy with its source and with every other restore | `DeleteSnapshot` (restored machines keep running). Also emptied at the next host start, together with `captures/` and `run/` |
| Frozen disk views | `captures/` | `0700` | a fork's or snapshot's disk at one instant | released with the last machine or snapshot that uses them; emptied at host start |
| Volumes | `volumes/<name>.img`, `<name>.json` | image `0600`, directory `0700` | all data written to the volume. **Durable**: survives machines and host restarts | `DeleteVolume` (unlinks; bytes are not overwritten) |
| Images | `images/layouts/<digest>/`, `tags.json`, `pins/` | `images/` `0700`, files `0600` | layers, which may carry secrets. A committed image contains the machine's root filesystem as it was, secrets included | `RemoveImage` (a tag removes the tag, a digest the content), `PruneImages` (untagged, unpinned images; also the build cache per the TypeScript README) |
| Saved image archives | the path you give `saveImage` | SDKs write `0600` beside the destination | the full image | delete the file |
| Build context and work | `build/work/<random>/`, `build/cache.img` | disk images `0600`; the work directories are created with the process umask (`TO CONFIRM`, `build/stage.rs:23`), so rely on a `0700` store | the whole context, step output, `ENV` values, files copied in. Errors and `error.detail` carry unsanitized build output (up to 64 KiB) | work files go at the end of the build and are swept at host start; the cache persists until `PruneImages` |
| Registry credentials | the file named by `registries[].password_file` | the host **refuses** a file readable by group or others (`mode & 0o077`) | a password or token. The host reads it at pull time, sends it only to the registry and its `token_hosts`, never across a redirect, and never returns it to an SDK | rotate or delete the file; the policy holds only its path |
| Command output, file transfers | memory of the host and SDK | none written by the host | anything a command prints or a file holds. Output beyond `maxOutputBytes` is dropped | n/a |
| QEMU stderr and guest console | memory, quoted in some errors | none written by the host | `TO CONFIRM`: how much of it reaches an error text (`nestlet-vmm/src/diagnostics.rs`) | n/a |

What to do:

1. Keep the store, socket directory and host configuration under a dedicated user and a filesystem you trust. The store code does no encryption of its own (none found in `system_disks.rs`, `volumes.rs`, `images.rs`).
2. Do not share snapshots, memory files or sealed disks; do not copy them between hosts. A snapshot is not a portable image and is refused on a host whose QEMU version, CPU or machine type changed.
3. Before `seal`, `commit` or `snapshot`, remove credentials from the guest or accept that they persist. Regenerate shared identity yourself after a restore (`restored.sharedIdentity`). A fork's child regenerates `machine-id` and SSH host keys before it first uses a network.
4. On teardown: destroy machines, `DeleteSnapshot`, `DeleteVolume`, `RemoveImage` and `PruneImages`, then delete retired disk generations by hand. Then check that `run/`, `snapshots/`, `captures/` and `build/work/` are empty.
5. Registry password files must be `0600` and owned by the host user.

## Rollback

Plan for rollback before you enable machines: **nothing is deleted automatically and v1 workspace ids are not converted** (`design.md`).

| Goal | How | Not reversible |
| --- | --- | --- |
| Stop using machines | Destroy each machine (`destroy()` / `Destroy`), or close the owner and wait `machineLeaseMs`; remove snapshots, then volumes (after the machine is stopped), then images | a destroyed machine's overlay (writes since the sealed disk) is discarded; a removed volume is unlinked, not recoverable; a removed snapshot is gone |
| Turn machines off on a host | remove the `system` section and restart the host. Machine calls then answer `UNIMPLEMENTED`; workspaces are unaffected. The store stays on disk untouched | restarting the host empties `run/`, `snapshots/` and `captures/`, so running machines and snapshots do not survive it |
| Go back to an earlier system disk | `seal` never changes the disk it came from; it publishes a new immutable generation whose parent is the old one, and never overwrites an id. Start from the earlier id (`openDisk(id)`, or `disk.parentId`) | a generation cannot be removed while a child, a stage or a running machine uses it; a force-stopped disk is never sealed |
| Go back to an earlier stage | `stages/<name>.<generation>.json` are kept; the library `SystemDiskStore::stage(name, Some(generation))` selects one. `TO CONFIRM`: no RPC or SDK call exposes stages (`api/nestlet/machines/v1/machines.proto`) | n/a |
| Remove everything | stop the host, delete `system.store` | everything in it, including durable volumes |

### API compatibility

The wire API was renamed. A client and a host must come from the same side of the change:

- Services are `nestlet.machines.v1.MachinesService` and `nestlet.host.v1.WorkspacesService`. The old paths `/nestlet.machines.v1.Machines/*` and `/nestlet.host.v1.Workspaces/*` are **gone**, not aliased, and methods were renamed (`Start` became `CreateMachine`, `Inspect` `GetMachine`, `Destroy` `DeleteMachine`, `Negotiate` `NegotiateCapabilities`, `ReadFile` / `WriteFile` `DownloadMachineFile` / `UploadMachineFile`, `CommitMachine` `PublishMachineImage`; [API names](../../api/README.md#names)). SDK public names are unchanged.
- Instants are `google.protobuf.Timestamp` (for example `observe_time`; the old `observed_unix_ms` is reserved).
- List calls (`ListImages`, `ListWorkspaces`) are paged with `page_size` and `next_page_token`; the SDKs follow the tokens. A raw gRPC client that read one reply as the whole list sees only the first page.
- `buf breaking` accepted this change through a `Breaking-API:` commit trailer ([API compatibility](../../api/README.md#wire-compatibility)).

So a client pinned to an older build **must be rolled back together with the host**: an older client calls paths a new host no longer serves, and a new client calls paths an older host does not have. Roll the host back with its matching guest assets (kernel, initramfs, boot image, agent) as the [runtime reference](../runtime/README.md#host-grpc-wire-contract) requires, and drain active workspaces first. A system disk sealed with an older agent cannot be snapshotted (`failed-precondition`) and one without the LAN-capable agent cannot get a bridge network; rebuild the disk, do not edit a sealed one. A host that lacks an operation the client uses rejects it (`UnsupportedHostError`, `failed-precondition`, `unsupported-capability`); check `negotiate()` first.

`TO CONFIRM`: whether anything outside this repository still calls `nestlet.host.v1` or `nestlet.machines.v1` by the old paths. The repository cannot show it (the earlier session notes record this as unknown).

## Migration from leases

> **Draft for review: the current lease users are not known to the author.** The mapping below is derived from the protos, the host code and the SDK READMEs, not from a real lease deployment. Do not treat it as a tested procedure. Questions for a maintainer are at the end.

Workspace leases (`WorkspacesService`: `CreateWorkspace`, `GetWorkspace`, `RenewWorkspace`, `ReleaseWorkspace`, `AttachWorkspace`, `ListWorkspaces`; `client.acquire` in TypeScript; `nestlet run`) are unchanged and still served on the same host. Machines are a separate service, not a drop-in replacement. Both can run on one host, so you can move callers one at a time.

### Concepts

| Lease / workspace | Machine |
| --- | --- |
| `imageId` from the host's `images` map (a local OCI layout directory) | a sealed system disk (`builder().system(disk)`), or an image in the machine catalog (`builder().image(...)`, filled by `loadImage`, `pullImage` or a build). The host `images` map is not the machine catalog |
| `acquire({ imageId, argv, env, guestTcpPort })` starts the workload | `CreateMachine` with `configured_image_id` (the same `images` map) boots a VM and runs no workload by itself; `StartMachineWorkload` starts one (`image_default` for the image's own command, or `argv`), once per `request_id`. `exec` and `RunMachineProcess` run further commands |
| `RenewWorkspace`, done by the SDK on a timer | the owner stream; no renew call |
| `release()`; expiry releases the workspace | `destroy()`, `await using`; owner loss reclaims the machine within `machineLeaseMs` |
| `lease_ms` bounds the lease | `lease_ms` is the grace without an owner |
| `max_active`, `max_records` | `max_machines` (default 4) |
| `lease.ready()` returns a loopback `host:port` | `machine.ip` after a bridge plan; you probe the service |
| `AttachWorkspace`: stdin, PTY, resize, streamed output | `RunMachineProcess`: the same (stdin, EOF, PTY and resize, streamed output, `env`, `cwd`, `user`). `exec` stays unary: literal argv or a shell string, `timeoutMs`, `maxOutputBytes`, buffered output |
| `nestlet run --network` (user-mode NIC, no forward) | the same command, now a machine with `Network.nat()` (needs `system.nat`); bridge plans are for system disks |
| none | system disks, `seal`, volumes, `fork`, snapshots with memory, files, image catalog, builds, commit |

### What workspaces still do that machines do not

- **Lease API in the Go SDK.** Go has none: Go callers use `nestlet run`, raw gRPC or the machine API.
- **Per-workspace limits.** `max_active` and `max_records` bound only workspaces; machines use `system.max_machines`.
- The TypeScript `createNestletClient`/`acquire` facade is still implemented over `WorkspacesService` (task 4.2 keeps it); the machine facade is its replacement, not a drop-in.

Since the convergence, machines also cover what this section used to list as missing: process streaming with stdin, PTY and resize, `env`/`cwd`/`user`, the image's default command, NAT for image machines and a forwarded guest TCP port (`guest_tcp_port`, needs `nat` and the `tcp_forward` capability).

### Steps

1. **Inventory** the callers (in this repository: none outside tests, the vendored `tinfra` workspaces package and the retained TypeScript facade; see `tasks.md` 1.2): `acquire(`, `CreateWorkspace`, `AttachWorkspace`, `nestlet run`. For each, note whether it needs a forwarded port, stdin, a PTY, `env` or `user`.
2. **Decide per caller.** Keep a lease where one of the items above is required. Move the rest.
3. **Prepare the host**: build and seal a system disk, add `system`, check `negotiate()` (`bridges`, `natNetwork`, `machineLeaseMs`, `files`, `images`, `memoryCheckpoint`, `liveDiskCapture`). Enabling `system` does not change workspaces.
4. **Replace the start.** `acquire` becomes `builder().system(disk).start()`; keep the client open for as long as the machine must live, and use `await using` or `defer machine.Destroy`.
5. **Replace the readiness and the endpoint.** Drop `guestTcpPort` and `lease.ready()`; give the machine a bridge plan, read `machine.ip` and probe your service.
6. **Replace the command.** The workload is no longer started for you: `exec` it, or start a service in the guest (for example a systemd unit in the disk).
7. **Replace the teardown.** Destroy the machine; if the caller can die without cleaning up, rely on `machineLeaseMs` and check `state` with `open(id)`.
8. **Re-check what you rely on**: cleanup after a crash, address reuse, and data you want to keep (a volume, a seal, a commit); none of it is created for you.
9. **Roll back** per the section above; the lease path is untouched until you delete its callers.

### Before and after

TypeScript (before: the TypeScript README's lease example; after: a system-disk machine):

```ts
// before
const lease = await client.acquire({ imageId: 'http', argv: ['/workload', 'serve-http'], guestTcpPort: 8080 });
const { host, port } = await lease.ready();
await lease.release();

// after: the service must already run in the disk, or be started by exec
import { Network } from '@nestlet/client';
const { machines } = client;
const disk = await machines.openDisk('base');
await using machine = await machines
  .builder('web')
  .system(disk)
  .cpus(2)
  .memoryMiB(1024)
  .network(Network.bridge('br0').dhcp())
  .start();
await machine.exec(['/workload', 'serve-http']); // returns when the command exits; a long-running server needs a service unit instead
console.log(machine.ip); // a confirmed address is not readiness: probe the service
```

Go (no lease API exists; the equivalent after):

```go
client, err := nestlet.Dial("/run/user/1000/nestlet/host.sock")
if err != nil {
	return err
}
defer client.Close()

disk, err := client.OpenDisk(ctx, "base")
if err != nil {
	return err
}
plan, err := nestlet.Bridge("br0").DHCP()
if err != nil {
	return err
}
machine, err := client.Builder("web").System(disk).Cpus(2).MemoryMiB(1024).Network(plan).Start(ctx)
if err != nil {
	return err
}
defer machine.Destroy(ctx)
result, err := machine.Exec(ctx, nestlet.Argv("/workload", "serve-http"), nil)
if err != nil {
	return err
}
fmt.Printf("%s %s\n", result.Stdout, machine.IP())
```

### Questions for a maintainer

1. Who still uses `acquire`, `CreateWorkspace` or `nestlet run`, and which of them need the forwarded port, stdin, PTY, `env` or `user`? The answer decides whether leases are deprecated or just kept.
2. Is there a supported way to publish the first system disk (`import_base` has no CLI or RPC)?
3. Should the machine service authenticate the socket peer and bind handles to the owner, as `design.md` states, or is the `0600` socket the intended boundary?
4. What should happen to machines and QEMU children when the host itself is killed? Should it handle `SIGTERM` and destroy machines?
5. Does anything outside this repository call the pre-rename gRPC paths?
6. Is `@nestlet/client` the final package name, and is the Go module path public and tagged?
7. Should a stage (`publish_stage`, `stage`) and disk removal be reachable through the API?

## Image machines: configured images, network and protocol rules

How the convergence resolved the points of task 1.3, checked against the code. Paths are under `crates/nestlet-runtime/src`.

**Configured images.** `CreateMachine` takes exactly one of a sealed disk, a catalog image and `configured_image_id`, which names an entry of the host's `images` map (a local OCI layout directory; `images` stays mandatory in the host configuration). The host resolves it in Rust (`host_grpc/machines/workload.rs`, `configured_layout`; `NOT_FOUND` if unknown). The layout is never touched: `nestlet_images::stage` copies it into a private session directory of the catalog (opened without following symlinks, lowercase SHA-256 blob names only, at most 16 GiB and 1024 blobs per import), the copy is described and scanned against the OCI limits, published by manifest digest without a tag and deleted. A layout already imported is deduplicated. The imported image stays in the catalog after the machine (`prune` removes it once nothing pins it) and cannot be removed while a machine pins it; the machine holds a shared lock on the digest for as long as it exists (`images.rs`). Errors never include host paths ("the configured image could not be imported"). The image's command is read from the imported config by `StartMachineWorkload(image_default)`; the CLI reads the original layout to choose a default command for `nestlet run`.

**Network.**

| Machine | `nat` | bridge plan | volumes | forwarded port |
| --- | --- | --- | --- | --- |
| image | yes if `system.nat` and the backend offers a user NIC; the guest configures itself | no | no | `guest_tcp_port` with `nat` and `tcp_forward` |
| system disk | yes | yes, only approved bridges, DHCP or static, confirmed by the guest within `network_timeout_ms` | yes | with `nat` |

Refusals: `unsupported-for-image-machines` (bridge or volumes on an image machine), `network-unavailable` ("nat network is not available" without `system.nat`), `bridge-not-approved`. `NegotiateCapabilities` reports `nat_network`, `tcp_forward`, `bridge_network`, `bridges`, `default_bridge`, `machine_process` and `machine_lease_ms`; the CLI refuses `--network` unless `nat_network` is set. The loopback port of a forward is reserved without atomicity.

**Limits.** Process requests: at most 1024 arguments and environment entries, 16384 bytes per string, 256 bytes of user, 65536 bytes per request, absolute `cwd`, unique environment keys; stdin frames of 8 KiB and 1 MiB in total, a queue of 4; 10 s for the first message. Pages: 100 by default, 1000 at most; a malformed or foreign token is `INVALID_ARGUMENT`. Retained finished machines: 1024 per host session. Start timeout 120 s (at most 600 s), network 30 s, exec 60 s. `max_machines` 1 to 64, `lease_ms` 1000 to 300000.

**Authorization.** Only the host's own user (`peer_allowed` closes other UIDs; the socket is `0600` in a `0700` directory). There is no separation between processes of that user and no per-handle owner check; whether to add one is question 3 below.

**Errors.** Every failure carries an `ErrorInfo` with domain `nestlet.dev` and a reason from `api/nestlet/machines/v1/errors.proto`; a status without its own reason gets the generic one. Guest refusals map to `INVALID_ARGUMENT`, `RESOURCE_EXHAUSTED`, `DEADLINE_EXCEEDED`, `UNSUPPORTED_CAPABILITY` (metadata `capability`) and otherwise `UNAVAILABLE`. A workload takes a UUID `request_id`; `image_default` and `argv` are exclusive (`INVALID_ARGUMENT`); replaying a `request_id` with other input is `ALREADY_EXISTS`.

**Cancellation and reconnection.** Cancelling a `RunMachineProcess` stream ends its process. Stop, delete and lease expiry end every process before the guest is released (`ABORTED`, "the machine is stopping"). Losing the caller of `StartMachineWorkload` does not stop the workload; the same request replays to the same result. A new `OwnMachine` replaces the previous owner stream, which fails with `ABORTED`. In `LEASE` ownership the TTL starts when the machine is running; `RenewMachineLease`, expiry and release are serialized, and an expired lease is not revived. Results live as long as the host session.

## Where this was checked

`crates/nestlet-runtime/src/host_grpc.rs` (configuration), `host_grpc/machines.rs` (owner, grace, snapshots, identity), `system_disks.rs`, `volumes.rs`, `images.rs`, `captures.rs`, `build/`, `registry/policy.rs`, `lifecycle.rs`, `crates/nestlet-vmm/src/tap.rs`, `api/nestlet/machines/v1/*.proto`, `sdks/go/src/host.go`, `sdks/typescript/src/host/`, and the READMEs of the runtime, the API and both SDKs. Evidence for each capability is tabulated in the [conformance evidence](../runtime/conformance-evidence.md).
