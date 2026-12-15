# Design

## Context

`sdks/typescript` manages leases over a private Unix socket. `nestlet.host.v1` selects preconfigured local layouts and launches an explicit command. Neither a lease nor the lifetime of that command is a durable image or a restartable machine. QEMU currently attaches user networking; a guest setting an address on that link does not put it on the LAN.

## Goals / Non-Goals

Let a TypeScript caller prepare an image once, use it across independent machines and choose what survives teardown. Keep offline operation possible. Do not emulate Docker's daemon, automatically publish packages, change v1, or promise portable VM memory. No automatic LAN access, bridge provisioning or host-wide network changes.

## Decisions

### Public surface

Use named exports, immutable fluent plans and async terminal operations. The proposed `nestlet` entry point binds lazily to a private socket selected by `NESTLET_SOCKET`; missing configuration fails on first operation. Never implicitly start a privileged daemon. Keep `@nestlet/client` for explicit low-level leases; share transport and renewal internals, not two ownership implementations. Verify package naming before distribution.

```ts
import { Image, Machine, Network, Snapshot, Volume } from 'nestlet';

const base = await Image.pull('docker.io/library/debian:12');
const app = await Image.from(base)
  .network('nat') // build steps only
  .run('apt-get update && apt-get install -y python3')
  .env('APP_ENV', 'production')
  .workdir('/app')
  .copy('./src', '/app')
  .build('api:1');

await using vm = await Machine.builder('backend')
  .image(app).cpus(2).memory('2GB').disk('20GB')
  .network(Network.bridge('br0').dhcp())
  .start();
const { stdout } = await vm.exec(['python3', '--version']);
await vm.files.write('/app/version', stdout);
const saved = await vm.commit('api:configured');
```

`Machine.start('api:1')` resolves a local tag. Strings never cause a pull. `network('dhcp')` requires a default bridge; `network('nat')` is outbound user networking. Static example (illustrative, not a reservation):

```ts
const lan = Network.bridge('br0')
  .ip('192.168.1.100/24').gateway('192.168.1.1').dns('1.1.1.1');
const data = await Volume.create('api-data', '50GB');
await using server = await Machine.builder('persistent')
  .image(saved).network(lan).mount(data, '/data').start();
```

### Resource references and parallel forks

Resolve a string only in the expected resource kind: `Machine.start` and `.image` take an Image or local tag/digest, `.system` a SystemDisk or generation ID, `.mount` a Volume or name/ID, `Machine.restore` a Snapshot or name/ID and `Machine.fork` a Machine or name/ID. A string passed to fork never means an image. Resolve once under the owner's authority, pin the generation for the operation and replay against that identity. Never re-resolve a stale object by name. `Machine.builder()` and quick starts need no name.

```ts
await using base = await Machine.builder('base').image(saved).start();
await base.files.write('/app/role', 'worker');

const [web, database, cache] = await Promise.all([
  Machine.fork(base, { name: 'web', cpus: 2, memory: '4GB', network: 'dhcp' }),
  Machine.fork('base', { name: 'database' }),
  Machine.fork(base),
]);
```

`Machine.fork(base.id)` also selects the same source. Each result owns a separate lease. Dispose each successful result even if another request fails; use `Promise.allSettled` when coordinating partial failures. A fork needs no `seal`, `commit` or named snapshot. Use `seal` for a durable server stage, `commit` for a reusable OCI image and restore for live state:

```ts
await using worker = await Machine.start(saved);
await worker.snapshot('ready');
await using restored = await Machine.restore('ready');
```

### Ownership and transport

Add a separately negotiated resource service, not optional fields that an older server could ignore. Use generation-bound IDs for resources and operation IDs for mutations. Authenticate local socket access, bind handles to the owner and host, and reject stale handles after delete/recreate. Stream bounded archives, command output and files with cancellation and backpressure. Validate again on the host. Extend guest control via negotiated features for root-scoped file access, network configuration, mount management and quiescence. Never infer support from host OS alone.

`start` creates a leased writable overlay and controlled guest, not an image entrypoint process. Stop terminates the VM and releases attachments but keeps the overlay; restart rechecks mounts and addresses. Destroy releases the overlay after confirmed termination. Preserve observable cleanup errors on disposal and expiry. Durable catalog entries, volumes and named checkpoints outlive leases. Serialize stop, commit, snapshot and fork against the same machine. On lost replies reconcile by operation ID instead of blind retry.

### OCI rather than a private image format

Reuse local OCI verification and processing limits. Resolve mutable tags once, pin all referenced content and publish by atomic catalog update only after verification. Serialize collection against pinning and publication. Transfer OCI layout archives for `Image.load(path)` and `Image.save(ref, path)`; publish exports via temporary files. Never send local paths as host authority.

Use a separately provisioned isolated BuildKit worker rather than implementing a Dockerfile interpreter. Compile the fluent form to ordered build operations with literal argument handling, not interpolated Dockerfile text. `Image.dockerfile(path)` uses the containing directory as context; fluent copy uses the caller's working directory. Apply ignore rules and reject traversal and escaping links before transfer. Resolve bases locally; reject implicit fetches, external frontends, privileged entitlements and unapproved mounts. Network access is separate from registry acquisition. Cache verified outputs; use `build(tag, { cache: false })` for mutable remote inputs. Engine provisioning and dependency review precede enabling builds.

For commit, quiesce writes, take a stable disk view and resume the source even on failure. Diff against the pinned base, encode deletions as OCI whiteouts, exclude runtime mounts and overrides, verify and publish. Refuse when consistency cannot be established. This is filesystem consistency, not a database transaction or a filter for credentials written by applications.

### Attachments and checkpoints

Use an administrator-prepared Linux bridge and a narrowly authorized TAP allocator passing an owned descriptor to QEMU. No arbitrary host commands. Reserve MAC and static address per bridge, use guest duplicate detection and bound DHCP setup. Operators must exclude static addresses from DHCP pools; local checks cannot guarantee LAN uniqueness. Treat LAN workloads as trusted. Volume ownership is exclusive; use dedicated storage and a guest mount outside the committed filesystem diff. Reacquire by identity, not name.

For snapshots coordinate disk and memory under a backend pause, resume the source on every path and atomically publish a compatibility manifest. Rebind control and NAT on restore, refresh identity where supported and report residual shared state before use. Reject incompatible CPU/backend state. Protect checkpoints as sensitive memory, not portable images.

For fork, negotiate consistent live disk capture independently of RAM checkpoint support. Quiesce writes, freeze a private immutable disk view, pivot the parent to a writable overlay and resume it even on failure. Serialize capture against other source mutations, not independent child boots. Concurrent requests need not capture the same instant. Pin backing until the last dependent exits. Boot a fresh guest from each view, regenerating machine and SSH host identities on prepared server guests before network exposure. Fail closed if safe capture or identity separation is unavailable. Neither operation accepts a source with a bridge or mounted volume. A fork may request a new authorized DHCP attachment; never reuse an existing reservation.

### System disks: a bootable disk, not a larger OCI workspace

Use the same Machine lifecycle but a distinct `SystemDisk` source. The first target is a controlled Linux/QEMU/KVM host with administrator-prepared QCOW2 disks, compatible firmware, distinct per-machine IDs and SSH keys generated at first boot, and the agent installed as a systemd unit. Boot the disk's own bootloader and kernel. Keep control on virtio-serial, independent of nftables, VPN routes and sshd. Do not mount the host Docker socket. This path does not depend on BuildKit, registry pulls or RAM snapshots.

```ts
import { Machine, Network, SystemDisk } from 'nestlet';

await using server = await Machine.builder('server')
  .system(await SystemDisk.open(diskId))
  .network(Network.bridge(approvedBridge).dhcp())
  .start();
```

`approvedBridge` is an administrator-approved bridge, not an assumed interface name. Do not infer isolation or Internet access from the subnet; retain the administrator's network policy.

After a guest has been prepared, `vm.seal(name)` shuts it down gracefully and publishes its overlay as a new immutable generation. Require graceful shutdown and confirmed exit; never promote a force-stopped disk. Validate a bounded, local, managed backing chain, pin ancestors, then atomically publish a named set of generations (a stage) only after every seal succeeds. Record parent digest and boot profile including any persistent firmware state. Keep incomplete generations out of stage selection and reclaim only unreferenced data. This is a coordinated offline stage, not a live distributed snapshot.

Each start opens a selected generation with a new overlay and private firmware state, boots from power-off, and discards that overlay on destroy. Stop/start preserves a machine's writes; destroy and create reset them. Roll back by selecting a previous stage after teardown. Imported disks are verified offline copies; the originals are never written.

## Risks / Trade-offs

- A builder executes arbitrary code. Disable builds if isolation, quotas or cleanup cannot be enforced. Restrict pull destinations and credential forwarding across redirects.
- Persistent artifacts consume disk and may retain sensitive bytes. Enforce quotas, explicit removal and reference-aware collection. Surface failed cleanup instead of recycling uncertain storage.
- Capabilities vary by backend. Start with controlled Linux/QEMU fixtures; no implicit VZ or other platform parity. Extend the existing backend conformance effort rather than duplicating its runner.
- Roll out service and SDK features behind negotiated capabilities. Disable new admissions independently, drain leases and retain durable data for explicit export or removal before downgrade. No conversion of v1 IDs or automatic deletion on rollback.
