# `nestlet`

Start disposable Linux virtual machines from Node.js or TypeScript, run commands in them and read the output. A machine boots from an OCI image such as `alpine` or `python`, with its own kernel. This package is experimental.

```sh
npm install nestlet
```

[Guide](https://luqueee.dev/docs/nestlet/typescript/) · [API reference](https://luqueee.dev/docs/nestlet/reference/typescript-api/) · [Platform compatibility](https://luqueee.dev/docs/nestlet/compatibility/) · [Security](https://luqueee.dev/docs/nestlet/security/)

Importing the package does not start a runtime. The examples use `await using`, which Node.js 24 runs without a build step.

## Start a machine

The embedded runtime requires Linux x86-64, accessible `/dev/kvm`, and user namespaces. The matching engine package contains QEMU, helpers, firmware and guest assets, so it adds tens of MiB to the download. A missing image is pulled from Docker Hub.

On an Apple Silicon Mac, install a [macOS host](https://github.com/tinfra-dev/nestlet/blob/main/docs/runtime/README.md#macos-host) with `nestlet daemon install` and set `NESTLET_SOCKET` to the socket it prints. It needs a host 0.7.3 or later and an SDK newer than 0.8.2.

On Windows x86-64, install a [Windows host](https://github.com/tinfra-dev/nestlet/blob/main/docs/runtime/README.md#windows-host) with `nestlet daemon install` and set `NESTLET_SOCKET` to the pipe it prints. It needs an SDK newer than 0.8.2. The embedded runtime does not run on Windows.

```ts
import { Machine } from 'nestlet';

await using machine = await Machine.start({ image: 'alpine' });
const result = await machine.exec(['uname', '-a']);
console.log(new TextDecoder().decode(result.stdout));
```

The SDK starts an in-process runtime on first use and destroys the machine when the scope exits. Machines, memory snapshots and registered volumes keep this runtime open; it closes once no operation is running and none of them remain. Images and disk snapshots stay on disk until you remove them. To attach to an existing host instead, set `NESTLET_SOCKET` to the absolute path of its Unix socket, or to its pipe on Windows. See [Machines from system disks](#machines-from-system-disks) for network, image and workload operations. The generated gRPC client is available from `nestlet/grpc`.

## Explicit host client

`createNestletClient` connects to a host you name and exposes the machine API as `client.machines`:

```ts
import { createNestletClient } from 'nestlet';

const client = createNestletClient({ socketPath: '/private/nestlet/host.sock' });
try {
  const { systemDisks } = await client.machines.negotiate();
} finally {
  await client.close();
}
```

Without `socketPath`, `createNestletClient()` owns an embedded runtime. Creating and closing an unused client starts nothing; the first machine operation initializes it. The SDK does not select a system socket or `nestletd` from `PATH`, and it does not fall back to either if initialization fails. `HostSetupError` reports missing or incompatible artifacts and unavailable prerequisites.

Closing a client destroys the machines it still owns and waits for runtime shutdown. An explicitly addressed host is borrowed and is not stopped by `close()`. Machine disks, imported disks and memory snapshots last only for the runtime. Images and disk snapshots stay on disk for later runs. An explicitly selected host directory remains after shutdown. The OS may retain data in swap, core dumps, logs or freed disk blocks.

### What stays on disk

An embedded runtime keeps its files in `~/.local/state/nestlet/sdk`, or `$XDG_STATE_HOME/nestlet/sdk` when that is set. Pulled, built and loaded images stay there, so a second run starts without downloading them again. Machines go in a directory of their own, which `close()` removes. If the process is killed, the next runtime removes it.

```ts
const client = createNestletClient({ dataDir: './.nestlet', imageCacheLimitMiB: 51200 });
```

- `dataDir` selects another directory. It must be on a local disk and closed to other users; a missing one is created. Several programs can use one directory at the same time. For the `Machine` API, set `NESTLET_DATA_DIR` to an absolute path.
- `imageCacheLimitMiB` is the space images may take, 20 GiB by default. Above it, a pull or a new runtime deletes pulled images, least recently used first. Images in use stay, and so do those you built, loaded or tagged and those a disk snapshot uses. Disk snapshots have no limit of their own.

To free everything, delete the directory while no program uses it. Neither option works with an external host. A machine that writes to a full disk gets an I/O error.

### Engine

The version-matched `@nestlet/engine-linux-x64` package contains the native addon and engine assets. Installation supplies them; the SDK does not download them on first use. Linux x86-64 and usable `/dev/kvm` are required.

## Generated gRPC client

`nestlet/grpc` exports the generated machine messages and service, plus
`createMachineGrpcClient(socketPath)` for a local Unix socket or Windows pipe. This exposes the
protocol directly: callers must manage the `OwnMachine` stream, process streams,
request IDs, cancellation and cleanup themselves.

## Machines from system disks

`client.machines` starts machines from system disks or OCI images. For an embedded client, import a standalone QCOW2 containing a bootable system with the Nestlet guest agent. Nestlet copies it without changing the source; the imported disk disappears when the client closes, and its disk snapshots stay. Memory snapshots require a system-disk machine. An explicitly connected external host uses its own disk store and cannot import a local disk through this method.

```ts
import { Network, createNestletClient } from 'nestlet';

const { machines } = client;
const { bridges } = await machines.negotiate(); // also defaultBridge? and natNetwork
const disk = await machines.importSystemDisk({
  path: './ubuntu.qcow2',
  id: 'base',
  role: 'server',
});
await using machine = await machines
  .builder('web') // the name is optional and unique among live machines
  .system(disk) // a SystemDisk or its id
  .cpus(2)
  .memoryMiB(1024)
  .network(Network.bridge(bridges[0]).dhcp()) // optional; no network by default
  .start();
const { exitCode, stdout } = await machine.exec('uname -a', { timeoutMs: 10_000 }); // a string runs through the guest shell
await machine.exec(['ls', '-l', '/']); // an array is literal argv
await machine.stop();
const next = await machine.seal('base-2'); // a new generation, parent 'base'
```

A builder that sets no `cpus` or memory uses the host defaults of 1 CPU and 512 MiB; select a `system` disk or an image. The SDK checks input shape and representability; the host enforces workload policy. `start()` sends a generated `request_id`; after a lost connection it retries once with the same id, so the host replays the original machine, and never retries any other failure. A nonzero exit or a guest signal resolves with `exitCode` or `signal`; transport and host failures reject with `MachineError` (`kind` is the gRPC class, the host's own text is never exposed). Output beyond `maxOutputBytes` is dropped and flagged by `stdoutTruncated` / `stderrTruncated`. `destroy()` is idempotent and `await using` calls it even when the scope throws; closing the client destroys the machines it still holds.

### Networks

A machine has no network unless a plan says otherwise. `.network()` (also `network` in `StartOptions` and in fork options) takes one of (`.networkTimeoutMs(ms)` bounds `start()`'s wait for the guest, see below):

```ts
Network.bridge('br0').dhcp(); // an approved bridge, DHCP requested
Network.bridge().dhcp(); // the host's default bridge (`negotiate().defaultBridge`)
('dhcp'); // shorthand for the line above, never NAT
Network.bridge('br0').static({
  address: '192.168.50.10/24',
  gateway: '192.168.50.1',
  dns: ['9.9.9.9'],
});
Network.nat(); // only where `negotiate().natNetwork` is true
```

There is no default addressing: a bridge plan picks `dhcp()` or `static()` explicitly, and there is no `Network.dhcp()`. Plans are frozen plain objects. The SDK checks their shape and IPv4 syntax; the host checks network policy, including DNS uniqueness and whether the requested network is available. Forks never inherit the source's network.

The host attaches a per-machine TAP to the bridge and reserves a static address on that bridge for the machine. These host refusals have their own `MachineError.kind`:

| `kind`                | Host refusal                                                                                                                          |
| --------------------- | ------------------------------------------------------------------------------------------------------------------------------------- |
| `bridge-not-approved` | the bridge is not in the approved list                                                                                                |
| `network-unavailable` | no default bridge is configured, NAT is not offered, or the host cannot create or attach the TAP (the host network is left unchanged) |
| `network-timeout`     | the guest did not confirm its network in time or found a duplicate address; no machine remains (`error.detail` has the reason)        |
| `address-in-use`      | another machine holds that static address on that bridge                                                                              |
| `invalid-argument`    | the plan is malformed (the host repeats the checks above)                                                                             |

### Observed network

`machine.ip` and `machine.network` report what the guest confirmed, not what was requested. A bridge or NAT machine's guest agent applies the plan (DHCP, or the static address, gateway and DNS written to its network configuration) and reports what the kernel then shows. `start()` waits for that confirmation, up to `networkTimeoutMs` (0 selects the host default of 30 s; maximum 600000 ms; also in `StartOptions`), and returns the machine with `network` filled. If the guest does not confirm in time, or detects a duplicate address, the start fails with `MachineError` `kind: 'network-timeout'` (`error.detail` is the guest's reason, such as `duplicate address`), the machine is torn down and its TAP and reservation are released; nothing is substituted.

```ts
machine.ip; // '192.168.77.20', or undefined unless the last observation is `configured`
machine.network; // frozen, or undefined for a machine without a network
// { state, mode: 'dhcp' | 'static' | 'nat', address?, prefix?, gateway?, dns, mac, detail?, observedAt?: Date }
await machine.refresh(); // reads the host's current observation (also `state` and `mounts`)
```

`state` is `configuring` (no address yet), `configured`, `lost` (it had an address and lost it) or `unknown` (the guest cannot be asked right now). `address`, `prefix`, `gateway` and `dns` are present only in `configured`; in any other state they are absent, never the previous values, and a stopped or destroyed machine has none. `observedAt` is when the host last heard from the guest. The observation is refreshed by the lease renewal, `stop`, `restart`, `seal` and `refresh()`; between those it is the last one received, so check `observedAt` or call `refresh()` before relying on it, and an older observation never replaces a newer one. A lease change shows as the new address on the next refresh.

What this does not promise: a confirmed address does not mean a service on the machine is ready or reachable (check the service itself), and `machine.network` does not change by itself without one of the reads above. Static configuration is confirmed only when the guest's kernel shows the address, route and resolvers; DHCP lease and duplicate-address behaviour are those of the guest image.

### Leases

A machine lives while its owner holds a stream open to the host (`MachinesService.OwnMachine`). The SDK opens it for every machine it returns, keeps it open while the machine is stopped and cancels it when the machine is destroyed or the client closes; there is no timer. When the stream ends (the process exited or was killed, or the connection went silent beyond the host's HTTP/2 keepalive) the host reclaims (destroys) the machine, running or stopped, within `machineLeaseMs` from `negotiate()`, the most it outlives its owner. A new machine has the same bound to get its first owner. A machine the host reclaimed has `state` `'destroyed'` and later calls reject with `MachineError`. A stopped machine retains its disk only while it is owned. The stream is not reopened if its connection drops: a machine whose owner lost its connection is reclaimed.

### Detached machines

`createMachine({ ..., detached: true })` creates a machine with no owner: no stream, no lease and no grace. It lives until `destroy()` (or `deleteMachine(id)` from any client) removes it. A detached machine booted from an image is kept when the host stops and listed `stopped` by the next host, where `restart()` boots it again with its files (see the machines guide for what is not kept). Closing the client or calling `abandon()` leaves it running; `close()` does not destroy it. Combining `detached` with `lease` rejects with `MachineConfigError`. `OwnMachine` and `renewLease` on it fail with `failed-precondition`. Another client finds it with `listMachines()` and enters it with `open(id).spawn(...)`.

### Observe and abandon

```ts
const observer = await client.machines.open(machine.id); // read-only; rejects with `not-found` for an unknown or reclaimed id
await observer.refresh(); // asks the host again; `not-found` once the machine is gone
machine.abandon(); // stop keeping the machine alive, without destroying it
```

`open(id)` calls `GetMachine` and returns a `MachineObserver`: `id`, `name`, `state`, `mounts`, `ip`, `network`, `imageDigest`, `refresh()`, `workload()` and `spawn()` (a process in the machine), with no `exec`, `stop`, `destroy`, `fork` or `seal`. It opens no owner stream and is not tracked by the client, so neither closing the client nor dropping the observer changes the machine. `abandon()` on an owned machine cancels its owner stream and removes it from what `close()` destroys; the host reclaims it within `machineLeaseMs`. The handle keeps working until the host says otherwise; call `destroy()` to remove the machine now.

### Restart

`await machine.restart({ startTimeoutMs?, signal? })` boots a stopped machine again from the disks it kept: a cold boot, so memory and processes are gone and the disk is as the guest left it. It keeps the same `id` and `name` and `state` becomes `'running'`. It is not available for a machine that had a volume (`kind: 'restart-unsupported'`), and a machine that is not stopped rejects with `failed-precondition`. A failed boot leaves the machine stopped with its disk, so it can be retried. A stopped machine keeps its disk until `destroy()`.

### Fork

```ts
const child = await machine.fork({ name: 'worker', cpus: 1, memoryMiB: 512 }); // or client.machines.fork(machine | id | name, options)
```

`fork` boots a new running machine from a live capture of the source's disk. Files written before the call are in the child; processes, memory and the source's network are not: the child cold-boots with no network unless `network` is given, and its CPU count and memory default to the source's. The child never takes the source's name. The host regenerates the child's identity, which costs a second boot, so a fork takes about two boots. The source keeps running and fork never touches it afterwards: destroying either leaves the other alone, and children keep working after the source is destroyed. A source that has been captured can no longer be sealed (`seal` fails with `failed-precondition`). Fork needs `negotiate().liveDiskCapture`; otherwise, a stopped or destroyed handle, a source on a bridge, or a source that is not running reject with `MachineError` `failed-precondition` (the first two without a request), an ambiguous source with `invalid-argument`, an unknown one with `not-found` and a duplicate child name with `already-exists`. A Fork request is retried once after a lost connection with the same `request_id`. The child belongs to the client like any machine: `await using` and closing the client destroy it.

### Snapshots and restore

```ts
const snapshot = await machine.snapshot('ready'); // or client.machines.snapshot(machine | id | name, name, { timeoutMs })
const again = await client.machines.builder('again').snapshot('ready').start(); // a Snapshot or its name
await client.machines.listSnapshots(); // the caller's snapshots of both kinds
await client.machines.removeSnapshot(snapshot); // resolves with the removed snapshot; its machines keep running
```

`snapshot` saves the disk of a running machine under a name, without stopping its processes. It works for system-disk and image machines. The snapshot stays in the data directory, or in the host's store, until you remove it, so a later program can start from it even if the image was deleted.

A machine started from a disk snapshot boots normally. It takes its own CPUs, memory, network and mounts, and has the files of the source but none of its processes. Directory mounts are not saved. A system-disk machine gets a new `machine-id` and SSH host keys. An image machine keeps every file the image or you wrote, so SSH host keys generated inside it are shared by all its copies; Nestlet itself writes no identity to its disk.

A snapshot of a system-disk machine is a full copy of its disk. Each snapshot or fork also adds a layer to the disk of the running source. With an in-process runtime, a system-disk machine accepts 14 of them in its life, and the next one fails with `failed-precondition`. To go on, start a machine from the last snapshot. Image machines have no such limit.

After its image is removed, an image machine still starts from the snapshot, but the default command of the image is gone: pass the command yourself.

Disk snapshots need `negotiate().diskSnapshots`. Without it the call fails before any request, because an older host would save the memory instead.

#### Memory snapshots

```ts
const live = await machine.snapshot('live', { memory: true });
const copy = await client.machines.restore(live, { name: 'copy' }); // a Snapshot or its name
copy.restored; // { clockRefreshed: boolean, sharedIdentity: string[] }
```

With `memory: true` the snapshot also holds the RAM of a system-disk machine, and lasts only for the host session. `restore` continues its processes where they were and never cold boots. The machine takes the snapshot's CPU count and memory and gets no network (there are no `network`, `cpus` or `memoryMiB` options). It also keeps the source's identity: `machine-id`, SSH host keys, hostname, entropy and boot id are shared with the source and with every other restore of the same snapshot, apart from what the guest confirmed it changed. `restored.sharedIdentity` lists them and `restored.clockRefreshed` is true only when the guest confirmed that its clock was set to the host's time. Regenerate shared identity yourself before such a machine is used. A restored machine is an ordinary machine: it runs commands, forks and stops like any other.

Saving and restoring memory need `negotiate().memoryCheckpoint`, and a guest agent that can resume a control session. A system disk sealed with an older agent is refused with `failed-precondition` before the machine is paused; rebuild the disk with a current agent. A restore refused because the host changed since the snapshot (QEMU version, CPU or machine type) rejects with `kind: 'incompatible-snapshot'` and `property` naming what changed.

#### Rules for both kinds

- A `Snapshot` is plain frozen data: `kind: 'snapshot'`, `id`, `name`, `containsMemory`, `sizeBytes`, `createdAt`, `sourceMachineId`, `cpus`, `memoryMiB`, `compatibility`, and `diskId` or `imageDigest` and `imageReference` depending on the source. It is not a `SystemDisk`, and neither is accepted in the other's place (`InvalidReferenceError`).
- A name is unique across both kinds. A taken one gives `already-exists`; an unknown one gives `not-found`.
- Restoring a disk snapshot, or starting a machine from a memory snapshot, fails with `failed-precondition`. Nothing is converted. `containsMemory` tells the kinds apart.
- `snapshot` and `restore` are retried once after a lost connection with the same `request_id`. `openSnapshot`, `listSnapshots` and `removeSnapshot` are never retried.
- The files can contain credentials: whatever the disk held and, with `memory: true`, whatever was in RAM. They are readable only by the host's user. Treat them as secrets.

### Volumes

```ts
const volume = await client.machines.createVolume('data'); // or createVolume('data', { path: '/srv/data' })
volume.path; // the host directory: the supplied path, or the managed one the host created
await using machine = await client.machines
  .builder()
  .system(disk)
  .cpus(2)
  .memoryMiB(1024)
  .mount(volume, '/data') // a Volume or its name; repeatable
  .mount(volume, '/seed', { readOnly: true, guestUid: 1000, guestGid: 1000 })
  .start();
machine.mounts; // [{ volume: 'data', path: '/data' }, { ..., path: '/seed', readOnly: true, guestUid: 1000, guestGid: 1000 }]; [] once it has stopped
const snapshot = await machine.snapshot('s', { memory: true, volumeMode: 'shared' }); // or 'copy'
const child = await machine.fork({ volumeMode: 'copy' });
// Remove the snapshot and stop every machine using the volume before unregistering it.
```

A volume is a named directory. With `path`, the runtime registers an existing absolute directory after checking the caller's access. Without `path`, an embedded runtime creates a directory and deletes it when the runtime closes. Removing a volume unregisters its name and leaves the directory in place while the runtime stays open; only a supplied `path` survives the runtime. With the `nestlet/machines` operations, a registered volume keeps the runtime open, so removing the last one can close it and delete the directory it created. A registered volume alone does not keep your program from exiting. The name is 1-64 of `[A-Za-z0-9_.-]` and does not start with a dot; `openVolume(name)` looks one up. A `Volume` is plain frozen data (`kind: 'volume'`, `name`, `id`, `path`, `mounted`), not tied to a client: the host resolves it by name, and by `id` when you pass the handle (see References). `path` is a path on the host's machine, which is not yours when the host is remote. Any number of machines can mount one volume; removing it while a machine has it mounted rejects with `kind: 'volume-in-use'`. A mount is read-write unless `readOnly: true`, and the guest sees its files owned by `guestUid:guestGid` (default `0:0`); the host validates both. Mount paths must be absolute and normalized (no `//`, `.` or `..` segments, no trailing slash, not `/`), use only `[A-Za-z0-9_./-]`, fit in 255 characters and never equal or nest one another; invalid names and options reject with `MachineConfigError` before any request, and path rules are the host's. A snapshot or fork of a machine with mounts needs `volumeMode`: `'shared'` keeps referring to the same live directories, `'copy'` takes independent copies, and without it the host refuses. A taken name gives `already-exists` and an unknown one `not-found`. Volumes need `negotiate().volumes`; without it all three calls reject with `failed-precondition` before any request. None of them is retried after a lost connection.

Disk snapshots leave mounts out and take no `volumeMode`. A shared memory snapshot keeps referring to the live directory; restoring it does not roll back its contents. A copied snapshot gives each restore its own copy; each copied fork also gets its own directory. Stop other host writers while copying if the copy needs to represent a consistent instant. A copy fails if the host user cannot reproduce the source ownership or extended attributes. The guest UID and GID select one visible owner per mount; they do not preserve distinct ownership for different guest users. Virtio-fs uses automatic cache policy.

If `virtiofsd` exits while a machine is running, a guest process accessing that mount can block. Remove the machine with `nestlet rm -f MACHINE` and start it again; unregistering a volume does not remove its directory.

### References

Every call that names a resource takes either its handle or a string. A handle selects the exact resource it was issued for; a string selects whatever the host currently calls that name. A reference of the wrong kind or shape (a `Snapshot` where a `Volume` is expected, a machine handle without an id, a malformed volume name, ...) throws `InvalidReferenceError`, a `MachineConfigError` subclass with the same `field`, before any request, even `negotiate`.

| Position                                               | Handle                                | String form   | Stale or ambiguous at the host                                                                              |
| ------------------------------------------------------ | ------------------------------------- | ------------- | ----------------------------------------------------------------------------------------------------------- |
| Boot image (`.image()`, `Image.*`)                     | `Image`: sends its digest and host id | tag or digest | handle of another host: `MachineConfigError` before any request; unknown: `not-found`                       |
| Boot disk (`.system()`)                                | `SystemDisk`: sends its id            | disk id       | `not-found`                                                                                                 |
| Volume (`.mount()`, `openVolume`, `removeVolume`)      | `Volume`: sends name and `id`         | name only     | a volume removed and created again under the name: handle `not-found`, string selects the new one           |
| Snapshot (`restore`, `openSnapshot`, `removeSnapshot`) | `Snapshot`: sends name and `id`       | name only     | same as volumes: stale handle `not-found`                                                                   |
| Fork or snapshot source                                | `Machine`: sends its id               | id or name    | destroyed machine's id `not-found`; a string that is one machine's id and another's name `invalid-argument` |
| Machine name (`name` option)                           | none, a name is never a reference     | n/a           | taken by a live machine: `already-exists`                                                                   |

A machine without a `name` is anonymous: the SDK sends no name and the host never invents one, so any number of anonymous machines coexist, each with its own `id`. The host's text for these failures is never exposed; only `MachineError.kind` is.

Retries after a lost connection (`start`, `fork`, `restore`, `snapshot`) resend the identical request, ids included. In the `nestlet/machines` entry point, a bare string given to `Machine.start` is still always a system disk id; use `{ image: 'tag' }` or an `Image` handle for images.

### Files

```ts
await machine.files.write('/etc/motd', 'hello\n', { mode: 0o644 }); // string = UTF-8, or a Uint8Array
const bytes = await machine.files.read('/etc/motd', { maxBytes: 4096 }); // Uint8Array
await machine.files.upload('./build/app.tar', '/srv/app.tar'); // streams a local file from disk
```

Bounded transfer of regular files by absolute path, in the machine's guest root (`/` of a system-disk machine, the image root filesystem of an image machine). It needs `negotiate().files` (otherwise `failed-precondition`) and a running machine; no file is larger than `negotiate().maxFileBytes`. `read` collects the whole file into one `Uint8Array`; `maxBytes` (a positive integer up to `maxFileBytes`) lowers the bound, and a longer file fails with `file-too-large` (the host default applies without it). `write` creates the file or atomically replaces it; the parent directory must exist and a link at the final component is refused. `mode` is 0..0o7777 and defaults to 0o644. `upload` is the only operation that reads a caller-selected local path: it opens it without following links, requires a regular file (a link, directory or pipe is refused with `MachineConfigError` for `localPath`), refuses a file over the bound before sending anything, streams it in 1 MiB chunks and aborts, leaving nothing in the guest, if the file changes size while it is sent. Invalid paths, modes and bounds throw `MachineConfigError` before any request. Host refusals are typed and never carry host text: `file-not-found`, `path-escape` (the path leaves the root or goes through a link) and `file-too-large`; an unknown machine stays `not-found`. Transfers are not retried after a lost connection.

### Images

A host with `negotiate().images` keeps a verified local catalog of OCI images. Images arrive by `loadImage`, `pullImage` or a build (see Builds); an `Image` is not a system disk (`builder().system(image)` throws `MachineConfigError`) but can boot a machine through `builder().image(image)` (see below).

```ts
const image = await client.machines.loadImage('/tmp/app.tar', { tag: 'app:1' }); // OCI layout tar
image.digest; // 'sha256:<64 hex>', the manifest digest; image.tags is ['app:1']
await client.machines.tagImage(image, 'app'); // 'app' means 'app:latest'
const detail = await client.machines.inspectImage('app:1'); // a tag or a digest; detail.layers, detail.config
await client.machines.saveImage(image, '/tmp/copy.tar');
await client.machines.removeImage('app'); // a tag removes only that tag; a digest deletes the content
await client.machines.pruneImages(); // { removedDigests, reclaimedBytes }
await client.machines.listImages();
```

Archives are OCI layout tars. `loadImage` streams the file in chunks of at most 1 MiB; the path must be an existing regular file no larger than `negotiate().maxArchiveBytes`, both checked before anything is sent. The host verifies the archive and adds nothing when it fails (`kind: 'image-verification-failed'`; the host's text is not exposed). `saveImage` writes the exact archive to a temporary file beside the destination and moves it into place only on success; it refuses an existing path and leaves no file when it fails or is aborted. Both take `{ signal }` to cancel the transfer, and `loadImage` takes `{ tag }`. Nothing is retried after a lost connection.

An `Image` is plain frozen data (`kind: 'image'`, `hostId`, `digest`, `tags`, `sizeBytes: bigint`, `createdAt` or `undefined`, `os`, `architecture`) and is scoped to its catalog: a handle whose `hostId` differs from the connected host's rejects with `MachineConfigError` (`field === 'image'`) before any request. An embedded catalog and its identity last for the runtime's lifetime. A string is only ever a tag (`name` or `name:tag`) or a digest resolved by the host, which answers `kind: 'not-found'` for anything it does not know. Removing content a machine uses rejects with `kind: 'image-in-use'`. `ImageDetail.config` is the image config parsed from JSON; it is data and is never executed.

### Pulling

`pullImage(reference, { platform?, signal? })` fetches an OCI image from a registry into the catalog and resolves with the same `Image` handle `loadImage` returns. It works only against registries the host's policy permits: Docker Hub (anonymous) unless the launcher's `system.registries` (a host started another way configures the same `registries` section in its own config). `negotiate()` reports `imagePull` and the permitted `registries`.

```ts
const system = {
  store: '/var/lib/nestlet/disks',
  firmware: { code: '/usr/share/OVMF/OVMF_CODE.fd', varsTemplate: '/usr/share/OVMF/OVMF_VARS.fd' },
  registries: [
    { name: 'docker.io', endpoint: 'registry-1.docker.io', tokenHosts: ['auth.docker.io'] }, // the default, anonymous
    {
      name: 'registry.example.com',
      username: 'ci',
      passwordFile: '/etc/nestlet/registry.pw', // mode 0600, read by the host only
      caFile: '/etc/nestlet/registry-ca.pem',
      tokenHosts: ['auth.example.com'], // token services the host may talk to
    },
  ],
};
// the policy above is the `registries` field of the host's host.json (snake_case: token_hosts, password_file, ca_file)
const image = await client.machines.pullImage('docker.io/library/debian:12');
image.tags; // ['debian:12'], Docker's short form; a reference by digest gets no tag
```

Registry rules: a reference's registry is its first path component when that contains `.` or `:` or is `localhost`, otherwise `docker.io`. A reference or platform the SDK can reject (empty, over 255 characters, control characters, a `platform` other than `linux/<arch>`), no `imagePull` (`kind: 'failed-precondition'`, no registries configured) and a registry outside `negotiate().registries` (`kind: 'registry-not-permitted'`) are refused before any request. `platform` must be this host's architecture, which is also the default. A pull can take minutes (the SDK waits up to 35 minutes) and takes `{ signal }` to cancel; it is not retried.

The host verifies what it fetched: manifest and blob digests, declared sizes and unsafe layer content (an archive that fails rejects with `kind: 'image-verification-failed'` and adds nothing). Only OCI images are accepted; Docker v2 schema images are refused. Other failures: `image-not-found-in-registry` (the registry has no such image), `registry-denied` (the image does not exist or the host has no access to it; registries do not say which), `unavailable` (network or registry trouble), `resource-exhausted` (too many pulls at once), `deadline-exceeded`. For these two, the error message names the image. The host's text is never exposed.

Credentials live only in the host policy: `username` and `passwordFile` are read by the host, never sent to or returned by the SDK, and `pullImage` has no credential option. The host never forwards credentials across a redirect, and sends them only to the registry itself and to `tokenHosts` you approved.

### Machines from an image

`builder().image(imageOrReference)` boots a machine from the local catalog instead of a system disk; it takes an `Image` handle (its digest is sent, so the machine pins exactly that digest) or a tag or digest string the host resolves; a tag or digest the catalog lacks is pulled first when the host permits a registry for it (Docker Hub by default), so `.image('alpine')` works on a fresh host. It shares the defaults (1 CPU, 512 MiB) and validation of the system form.

```ts
const machine = await client.machines.builder('app').image('app:1').cpus(2).start();
machine.imageDigest; // 'sha256:<64 hex>'; undefined for a system-disk machine
```

- Exactly one of `.system()` and `.image()`: both, or neither, reject `start()` with `MachineConfigError` before any request. An image machine takes `Network.nat()` and mounts, but not a bridge network.
- An `Image` handle from another host rejects with `field === 'image'` before any request; an image the host does not know fails with `kind: 'not-found'`. Starting needs `negotiate().images`.
- The machine pins the image's digest until it is destroyed, so removing that image fails with `kind: 'image-in-use'`.
- `seal` and `snapshot` with `memory: true` of an image machine fail with `kind: 'unsupported-for-image-machines'`. Its disk can be saved, and it can be forked.
- `exec` runs inside the image's root with the image's environment and user. The image's entrypoint and commands are never run.
- The first start of an image can take noticeably longer while the host prepares its filesystem.
- An external host's image cache and temporary directory must be on the same filesystem.

This slice covers negotiate, open a disk, start, exec, stop, seal, fork, snapshot, restore, volumes, the local image catalog, registry pulls, files and destroy. It cannot build images and has no static IPs.

## High-level machine API

The root package and `nestlet/machines` export the same lazy API. Importing it or calling `Machine.builder()` starts nothing. Without `NESTLET_SOCKET`, the first operation starts an embedded runtime; machines, memory snapshots and registered volumes keep it alive (disk snapshots do not). With `NESTLET_SOCKET`, the API attaches to the absolute socket path instead and does not manage that host. `Machine`, `SystemDisk`, `Snapshot`, `Volume` and `Image` are both handle types and objects of statics.

Use `await using` or `destroy()` for machines and remove the snapshots you no longer need. The runtime closes after its last operation, machine and memory snapshot. An empty or relative `NESTLET_SOCKET` or `NESTLET_DATA_DIR` is rejected with `MachineConfigError`, and so are both together.

```ts
import { Machine } from 'nestlet/machines';

// Quick start: a SystemDisk or a disk id. Defaults: 1 CPU, 512 MiB, no network, no name.
await using machine = await Machine.start('base', { cpus: 2, memory: '2GB', name: 'web' });
const { exitCode, stdout } = await machine.exec('uname -a');
console.log(exitCode, new TextDecoder().decode(stdout));
```

`Machine.start(source, options)` is the builder underneath, so both forms share defaults and validation. `source` is a `SystemDisk`, a disk id string, an `Image` handle, or `{ image: 'app:1' }` (a local tag or digest). A bare string is always a disk id; wrap an image tag or digest as `{ image: tag }` (type `ImageReference`) to boot it. Image machines support directory mounts and NAT, but not bridge networking.

```ts
import { Image, Machine } from 'nestlet/machines';

const image = await Image.load('/tmp/app.tar', { tag: 'app:1' });
await using fromHandle = await Machine.start(image); // pins image.digest
await using fromTag = await Machine.start({ image: 'app:1' }); // or Machine.builder().image('app:1')
console.log(fromHandle.imageDigest === image.digest);
```

Options are `name`, `cpus`, `memory`, `network` and `mounts: [{ volume, path, readOnly?, guestUid?, guestGid? }]`.

```ts
import { Machine, Network, SystemDisk } from 'nestlet/machines';

const disk = await SystemDisk.open('base');
await using machine = await Machine.builder('web')
  .system(disk)
  .cpus(2)
  .memory('2GB') // 1908 MiB: rounded up to whole MiB
  .network(Network.bridge('br0').dhcp())
  .start();
```

```ts
import { Machine, Snapshot } from 'nestlet/machines';

await using source = await Machine.start('base');
await using child = await Machine.fork(source, { memory: '1GiB' }); // or Machine.fork(source.id)
const ready = await source.snapshot('ready');
await using again = await Machine.start({ snapshot: 'ready' }); // or { snapshot: ready }
const live = await source.snapshot('live', { memory: true });
await using copy = await Machine.restore(live); // or Machine.restore('live')
console.log(copy.restored, await Snapshot.list());
await Snapshot.remove(live); // or Snapshot.remove('live')
await Snapshot.remove(ready);
await child.destroy();
```

```ts
import { Machine, Volume } from 'nestlet/machines';

const volume = await Volume.create('data'); // or Volume.create('data', { path: '/srv/data' })
await using machine = await Machine.start('base', { mounts: [{ volume, path: '/data' }] });
await machine.stop();
await Volume.remove(volume); // or Volume.remove('data'), once nothing has it mounted; only a supplied path survives the runtime
```

```ts
import { Image } from 'nestlet/machines';

const image = await Image.load('/tmp/app.tar', { tag: 'app:1' }); // OCI layout tar
const { layers, config } = await Image.inspect(image); // or Image.inspect('app:1')
await Image.save(image, '/tmp/copy.tar'); // never overwrites; no partial file on failure
await Image.tag(image, 'app'); // 'app' means 'app:latest'
await Image.remove('app'); // a tag removes only the tag; remove(image) deletes the content
console.log(layers.length, config, await Image.list(), await Image.prune());
const debian = await Image.pull('docker.io/library/debian:12'); // registry must be in the host policy
console.log(debian.tags);
```

A string is resolved only as the kind the parameter expects (an image tag or digest to `Image.*`, a disk id to `start`, a machine id or name to `fork`, a snapshot name to `restore`, a volume name to `mounts` and `Volume.remove`); the wrong kind of handle is a type error and, at runtime, a `MachineConfigError` before any request.

Sizes (`memory`) are bytes as a number or bigint, or a string: a positive integer or decimal with an optional case-sensitive unit. `B`; decimal `KB`, `MB`, `GB`, `TB` (powers of 1000); binary `KiB`, `MiB`, `GiB`, `TiB` (powers of 1024). Zero, negatives, unknown units, extra text and fractions of a byte are rejected, naming the field. Memory is rounded up to whole MiB and must fit 32 bits. This applies to `client.machines` too (`memory(size)` on the builder, `memory` in `ForkOptions`, any `createVolume` size). See Images for `Image`.

### Builds

A host with `negotiate().build` builds images from a Dockerfile inside a throwaway build VM that is separate from every machine: no host path is visible but the build context, a fresh boot per build, and no network unless you name one the host approved. Builds never pull: every `FROM` must already be in the local catalog (an `Image` handle, a tag or a digest; load or pull it first). Nothing is tagged unless the whole build succeeds. `client.machines.buildImage` is the low-level call used by the high-level statics.

A host enables builds with the `build` section of its `host.json`: `{ disk_id, networks?, cache_bytes?, max_context_bytes?, output_bytes?, cpus?, memory_mib? }`. `disk_id` names a system disk generation sealed with `crates/nestlet-runtime/tests/fixtures/system-disk/build-builder.sh` (the usual system disk plus pinned BuildKit and runc binaries). Builds run one at a time and share one persistent cache that `pruneImages` frees. The same build VM computes the layer of `machine.commit` (`negotiate().commit`); the build disk must come from the current `build-builder.sh` (it installs `nestlet-commit`) and the boot assets need an agent that knows `agent sync`.

```ts
import { Image } from 'nestlet/machines';

const base = await Image.pull('docker.io/library/debian:12');
const app = await Image.from(base) // an Image handle (pinned by digest), a tag or a digest string
  .run('apt-get update && apt-get install -y make') // a string runs through the shell
  .env({ MODE: 'release' })
  .workdir('/srv/app')
  .copy('src', '/srv/app/src') // relative to `context`, which is then required
  .run(['make', 'all']) // an array is the exec form
  .build('app:1', { context: './project', ignore: ['*.log', '!keep.log'], network: 'egress' });
console.log(app.digest, app.network, app.cachedSteps, app.totalSteps);

const web = await Image.dockerfile('./web/Dockerfile', { context: './web' }).build('web:1', {
  cache: false,
  timeoutMs: 600_000,
  signal: AbortSignal.timeout(900_000),
});
console.log(web.tags);
```

`Image.from(base)` and each step return a new immutable plan; nothing is read, validated against the host or sent until `.build(tag, options)`. The client sends the plan (base, ordered steps) and the host renders it to a Dockerfile: `FROM <digest or reference>`, then in declaration order `RUN` (the exec form for arrays), one `ENV` per key (values double-quoted, `\`, `"` and `$` escaped), `WORKDIR` and `COPY` (JSON form, so paths with spaces work). `Image.dockerfile(path)` reads the Dockerfile once at `build` (a regular file, never a link) and sends its text; the context defaults to its directory.

| Option      | Meaning                                                                                                                                        |
| ----------- | ---------------------------------------------------------------------------------------------------------------------------------------------- |
| `context`   | Context directory. Default: the Dockerfile's directory. Required when a plan has `copy` steps; a plan without them sends an empty context.     |
| `ignore`    | `.dockerignore`-style patterns, applied after the `.dockerignore` at the context root, if there is one.                                        |
| `network`   | A name from `negotiate().buildNetworks`. Absent: no network at all. The result's `network` is `none` or that name.                             |
| `cache`     | `false` runs every step again. Otherwise identical earlier steps are reused (`cachedSteps` of `totalSteps`), and the archive bytes are stable. |
| `timeoutMs` | Positive integer up to 2^32-1; absent selects the host default (a timeout is `deadline-exceeded`).                                             |
| `signal`    | Aborting cancels the build on the host (the call rejects with the signal's reason).                                                            |

The client lists the context directory and streams every directory, file and link in byte order, files in chunks of at most 1 MiB, with the `.dockerignore` at the context root and your `ignore` patterns; it filters nothing, packs nothing and renders nothing. The host applies the rules to what it receives and packs the archive (owner 0:0, modification time 0, mode bits kept) before any step runs: links are stored as links and never followed; sockets, pipes and devices are not sent. Ignore patterns: blank lines and `#` comments are skipped; `*`, `?`, `**`, a trailing `/` (directories only), a leading `/` (anchored) and `!` (negation, the last matching pattern wins); an ignored directory takes everything below it out, and there are no `\` escapes or `[...]` classes. A `copy` source is a literal path relative to the context: the host refuses the build (`kind: 'build-context-invalid'`, the source named in `detail`) when it does not exist, reaches through a link or is excluded by ignore rules; a `copy` source with `..` segments is a `MachineConfigError` (`field === 'copy'`). A context the host cannot accept (an entry that leaves it, a path over the archive format's 255 bytes) is also `build-context-invalid`; one over `negotiate().maxContextBytes` is `resource-exhausted`, counted over what the ignore patterns keep. Because ignored files are still read and sent, keep very large ignored trees (such as `node_modules`) out of the context directory.

Everything that can be checked locally is checked before the host builds: a base that is not an `Image` or a non-empty string (`InvalidReferenceError`), an `Image` of another host, empty commands, a relative `workdir`, environment names that are empty or contain `=`, whitespace, NUL or newlines, values with NUL or newlines, `copy` paths, the tag, a `network` the host does not list and `timeoutMs` (all `MachineConfigError` naming the field); the host checks the same plan rules again, and the context rules above. A host without `negotiate().build` is `kind: 'unsupported-capability'`.

The host accepts this Dockerfile subset: `FROM`, `RUN`, `COPY`, `ENV`, `WORKDIR`, `CMD`, `ENTRYPOINT`, `LABEL`, `USER`, `EXPOSE`, `ARG`. `ADD`, `ONBUILD`, `HEALTHCHECK`, `SHELL`, `STOPSIGNAL`, `VOLUME` and a `syntax` directive are refused (`invalid-argument`, with the line in `detail`).

Failures are `MachineError`s: `invalid-argument` (an invalid or unsupported Dockerfile, a bad tag or an unapproved network), `not-found` (a base image missing from the catalog), `build-failed` (a step failed), `deadline-exceeded`, `build-context-invalid` (the context breaks a rule, see above), `resource-exhausted` (context or result too large) and `unsupported-capability`. For builds and commits only, `error.detail` carries the host's diagnostics (the Dockerfile line, the failing step or layer computation, its exit status and bounded output), cut to 64 KiB with control characters other than newline and tab replaced. **Build and commit output and diagnostics can contain sensitive values (environment, secrets echoed by a step, file names) and are not sanitized.** Every other operation keeps host text out of its errors. A build is not retried after a lost connection.

### Commit

```ts
import { Machine } from 'nestlet/machines';

await using machine = await Machine.start({ image: 'app:1' });
const image = await machine.commit('base:1'); // or client.machines.commitMachine(machine, 'base:1')
await using next = await Machine.start(image);
```

`commit` publishes the filesystem of a running machine that was started from an image as a new local image: one layer over that image with what the machine added, changed and deleted, tagged `base:1`. It needs `negotiate().commit` (a host with `system.build`; without it the call rejects with `unsupported-capability` before any request) and does not apply to machines started from a system disk, which are sealed instead. The view is crash-consistent: the guest is synced and paused while the disk is copied, and the machine keeps running unchanged. RAM, processes, volumes, runtime-provided mounts and injected network configuration are excluded. **Files written to the root are committed as is, including secrets; do not commit a machine that holds sensitive data.** A commit is not retried and can be cancelled with `{ signal }`.

Failures are `MachineError`s with `operation` `commitMachine`: `unsupported-capability`, `failed-precondition` (the machine is not running or not an image machine), `invalid-argument` (bad tag), `not-found`, `commit-failed` (the layer computation failed), `deadline-exceeded` and `resource-exhausted`; `error.detail` carries the host's bounded diagnostics as for builds.

## Network exposure

Nothing is exposed by default: a machine has no network until a plan says otherwise, and no machine port is published to the host.

| Plan               | Reachability                                                                                                                                                     | Who allows it                                                                                                                       |
| ------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------- |
| none (default)     | no NIC                                                                                                                                                           | nothing to approve                                                                                                                  |
| `Network.nat()`    | user-mode NAT: the guest reaches the outside, nothing reaches the guest; there is no egress or DNS policy, so it may reach host and LAN services (runtime guide) | only where `negotiate().natNetwork` is true                                                                                         |
| `Network.bridge()` | a per-machine TAP on the bridge: the guest holds an address on that bridge's network and is reachable from whatever the bridge connects                          | only bridges the administrator approved (`host.system.bridges`, listed by `negotiate().bridges`); others give `bridge-not-approved` |

The SDK never falls back from one plan to another, and forks never inherit the source's network. The memory of a machine with a bridge or NAT network cannot be saved, and a machine that had volumes cannot be restarted (see "Snapshots and restore" and "Restart").

## Rollback

- **Previous system-disk stage:** `seal` never changes the disk it came from; it makes a new generation whose `parentId` is the old one. Start from the earlier generation: `Machine.start(disk.parentId)`, or `machines.openDisk(id)` then `builder().system(disk)`.
- **Snapshot:** `client.machines.removeSnapshot(snapshot)` removes it; machines already started or restored from it keep running. A disk snapshot stays until then; a memory snapshot lives only for the host session.
- **Package:** pin the previous release (`npm install nestlet@<version> --save-exact`). A host that lacks an operation the client uses rejects it (`UnsupportedHostError` or `failed-precondition`), so roll the host binary back together with the client if you rely on newer operations.

## Build and pack locally

From this directory, with Node 24, npm, Buf and the repository's pinned `protoc` 36.2 (or `PROTOC` set):

```sh
npm ci --ignore-scripts
npm run verify
npm pack
```

`npm run verify` also runs `npm run check:generated`, which rebuilds the generator (`cargo build -p nestlet-codegen`, or the binary named by `NESTLET_CODEGEN`) and fails when `src/facade/` is not what regeneration from `api/` produces; `npm run generate` rewrites it.

Install the resulting tarball into the consumer. It contains ESM JavaScript and TypeScript declarations; the gRPC bindings are generated from Nestlet's canonical proto during the build. No `protoc`, guest descriptor or Nestlet source checkout is required in the consumer.

## Publishing

The package is published as `nestlet` by the `sdk-release` workflow, through npm trusted publishing, together with the Go SDK's tag: `bun run release:prepare sdk <version>` from `scripts/`, merge, then run the workflow from `main` (see `docs/development/README.md`, "Guest assets", SDK releases). Nobody publishes from a workstation.

`@nestlet/client` was the one-release alias of the rename. It is published up to 0.3.0, every version deprecated ("renamed to nestlet"); its sources were removed from this repository.

## Source layout

- `src/client/` manages the public client's lifetime and its lazily opened host connection.
- `src/host/` uses an existing local host or owns a private process and socket directory.
- `src/machine/` is the machine SDK over the same connection; `src/machine/build/` holds image builds (the fluent plan and its argument checks, and the walk of the local context directory; the host renders, filters and packs).
- `src/model/` has the public types, one file per area (`core`, `build`, `commit`, `exec`, `files`, `images`, `restart`, `system`).
- `src/entry.ts` is the `nestlet/machines` entry point over `NESTLET_SOCKET`.
- `src/facade/` is committed output of `nestlet-codegen` from `api/nestlet/machines/v1/*.proto`: the read-only values the API returns (`Volume`, `Snapshot`, `SystemDisk`, `Image`, `HostCapabilities`, ...), the state strings, and the functions that read them from the protobuf messages. Edit the annotations in `api/`, not these files.
- `src/rpc/` maps the generated protobuf definitions in `src/generated/` to the internal host port.

`npm run build` generates the protobuf code and builds `dist/` with tsdown, one output file per source file with its declarations; sources import each other without an extension.

Effect manages asynchronous lifetimes internally. The public entry point only exposes plain TypeScript, Promises and cancellation signals. `architecture.json` records permitted imports; the checker also rejects leaked Effect, gRPC and protobuf types in the public declarations.

## Conformance scenarios

`api/conformance` holds language-neutral scenarios (JSON, validated by a schema) that name the OpenSpec scenario they verify; every SDK runs them with a runner of its own. This package's runner is in `test/conformance` and uses only the public API:

- `npm run check:conformance`: the schema, unique ids, and that every `verifies` is a real `#### Scenario:` heading, every operation, capability and reason exists. Part of `npm run verify`.
- `npm run conformance:fake`: runs them against a fake host, the built `nestletd` (`NESTLET_HOST_BIN`, or `../../target/debug/nestletd`) with a placeholder install directory and a QEMU stand-in, so no VM boots. Part of `npm run verify`.
- `npm run conformance:real`: the same against a real host; opt in, with the variables of the real-host tests below. Options (`node test/conformance/run.ts --host fake|real|embedded [--report FILE] [--only TEXT]`) go after `--`.
- `npm run conformance:embedded`: run applicable scenarios with the installed embedded engine, an empty `PATH` and isolated XDG directories. Set `NESTLET_OCI_ARCHIVE` for image scenarios.
- `npm run test:embedded`: exercise a real embedded VM, volume and cleanup with the same OCI fixture and usable KVM.

Both write `conformance-report.<host>.json` and print a summary: per scenario passed, failed or skipped, and the host kind. A scenario is skipped, never silently, when it is for the other host kind, when a fixture is missing, or when the host does not report a capability it needs (named). Run `npm run build` first. The format and what it cannot express: `api/conformance/README.md`.

## Real-host tests

The tests under `test/real/` boot real QEMU/KVM microVMs through a real `nestletd`; `npm test` does not run them. Run them with `npm run build && npm run test:real [test/real/<file>.test.mjs ...]` (all of them without arguments). They run through [Tinfra](../../../tinfra): `tinfra` is a dev dependency (0.2.0 or later: it has the `socket` readiness, `files` and `env` of `service()` that the `host` and `buildHost` bindings use). `tinfra.config.ts` declares what they need as values (`lab`, `host`, `buildHost`, `realClient`, `qemus`, ...); a test that leaves a QEMU process behind fails.

Every file needs `NESTLET_HOST_BIN` (the built `nestletd`), `XDG_DATA_HOME` (a directory laid out like an install: `nestlet/guest/<version>/{kernel,initramfs.cpio.gz,boot.qcow2,blank.qcow2,qboot.rom}`, `<version>` being the host crate's version), `NESTLET_CACHE_DIR`, `NESTLET_SYSTEM_DISK_STORE`, `NESTLET_SYSTEM_DISK_ID`, `NESTLET_OVMF_CODE` and `NESTLET_OVMF_VARS`; a run without them fails with one error naming every missing variable. Two more are needed only by some files:

- `NESTLET_BUILD_DISK_ID`: a disk generated by `build-builder.sh` in the system disk store, and the guest-oci assets. `build.test.mjs` and `commit.test.mjs` (the build VM; the boot assets need an agent that knows `agent sync`); they pull `busybox` from Docker Hub.
- `NESTLET_OCI_ARCHIVE`: the OCI fixture archive. `image-start.test.mjs`, `pull.test.mjs` and the image case of `commands.test.mjs`. `pull.test.mjs` also pulls `alpine` from Docker Hub.

`packed.test.mjs` runs the packed machines entry point against a real host under Node and Bun. Run one file at a time: the tests assume they own every QEMU process on the machine.

## Bridged forks lab

`bash test/manual/bridge-forks.sh` (after `npm run build`, with the real-host variables above) runs `test/manual/bridge-forks.mjs` in a disposable user and network namespace with a bridge `br0` and `dnsmasq`: three concurrent forks attached to it with DHCP get distinct MACs and leases, a bridged machine cannot be forked, and the children keep their addresses after the source is destroyed. Needs `dnsmasq`, `ip`, a C compiler and `/dev/net/tun`; no root.
