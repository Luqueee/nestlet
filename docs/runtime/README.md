# Nestlet runtime reference

[Project overview](../../README.md) · [Development checks](../development/README.md)

Run commands from the repository root. Examples use internal Rust APIs. A boot guest runs the agent; an optional workspace disk supplies the filesystem for your command.

[Consumer API](#run-a-command-from-an-oci-layout) · [Boot and control](#boot-and-control) · [OCI filesystems](#local-oci-filesystem-materialization) · [Workspace commands](#explicit-execution-in-a-prepared-workspace) · [Networking](#guest-networking) · [Processes and logs](#boot-guest-processes-and-logs)

## Run a command from an OCI layout

Configure trusted host assets once, prepare a local image into a private
cache, and start an offline workspace ready for commands. The initramfs must
contain the agent and the matching static `nestlet-oci-prepare` helper; the
blank disk is a standalone qcow2 with an empty ext4 filesystem. Create the
cache directory before configuring the host.

```rust
use nestlet_runtime::{Host, HostAssets, Output, RunOptions};
use std::path::Path;

fn run_fixture(
    assets: HostAssets,
    layout: &Path,
) -> Result<Output, Box<dyn std::error::Error>> {
    let host = Host::new(assets)?;
    let image = host.prepare(layout)?;
    let mut workspace = host.start(&image)?;
    let result = workspace.run(["/workload", "context"], RunOptions::default());
    workspace.stop()?;
    Ok(result?)
}
```

Construct `assets` with `HostAssets::new(kernel, initramfs, boot_image,
blank_disk, cache_dir, backend)`. Use `BackendConfig::Qemu { qemu: None,
qemu_img: None }` for tools from `PATH`; `mkfs.ext4` is still an asset
override. The OCI fixture used by the `consumer_api` conformance case
returns `ExitStatus::Code(0)`, stdout `cwd=/ uid=0 gid=0 FIXTURE=oci EXTRA=`
followed by a newline, and empty stderr.

A nonzero exit is still an `Output` with a confirmed status. The default run
captures up to 16 MiB per stream and waits up to five minutes after the start
acknowledgement; a timeout requests termination. Inspect start and preparation
errors for retained resources and retry cleanup when needed. Image ENTRYPOINT
and CMD never run automatically; `image.default_argv()` reports them as data.

Use `start_with` to opt into networking. Use the lower-level APIs below for
custom preparation limits, streaming output, or independent process handles.
This API does not provide a sandbox.

## Backend configuration

QEMU/KVM on Linux x86-64 is the primary backend. A `vz`
backend (Virtualization.framework, Linux aarch64 guest on Apple Silicon) has
run on one Mac only; see [VZ backend](#vz-backend-linux-aarch64-guest-on-apple-silicon).
The host selects one backend for both OCI preparation and normal workspaces. Offline
remains the default. The runtime validates platform, networking and machine
resources before creating instance files. The low-level Rust `WorkspaceConfig`
takes an `Arc<dyn Backend>`, a `Platform`, and `MachineResources` (1 vCPU and
256 MiB with `MachineResources::default()`). `Resources::prepare` now takes the
backend's disk store instead of the `qemu-img` executable. The host service
keeps the CPU and memory defaults.

**Migrating an existing launcher:** In `host.json`, add `"backend": {"kind":
"qemu"}` and move any `assets.qemu` and `assets.qemu_img` overrides into it.
The host rejects the old keys, a missing backend, and unknown kinds. In
TypeScript, pass `host.backend: { kind: 'qemu' }` and move any `qemu` and
`qemuImg` overrides there. Keep `mkfsExt4` in `host.assets`. For low-level
Rust callers, replace the individual QEMU tool paths in `WorkspaceConfig`
with `Arc::new(QemuBackend::new(qemu, qemu_img))`. Neither gRPC wire changes.

## VZ backend (Linux aarch64 guest on Apple Silicon)

**Status: experimental; run on one Mac.** The `vz` backend runs a Linux aarch64 guest on
Virtualization.framework. It has been exercised on a single machine (MacBook Pro, Apple M5, macOS
27.2.1, Swift 6.4.2) and nowhere else; the evidence table lists exactly what ran. It makes no claim
about other macOS versions, performance or isolation.

**How it works.** The runtime starts one signed `nestlet-vz-helper` process per machine
([`helpers/vz`](../../helpers/vz/README.md)). The helper takes flags only, boots the kernel and
initramfs directly, attaches the disks as virtio block devices in order, an entropy device, and
connects the guest's `nestlet.control` console port to the runtime's control socket byte for byte,
so the readiness bytes and control protocol are the same as with QEMU. The helper's exit is the
machine's exit and killing it stops the VM; its stderr (including the guest's boot console) is
reported as `vz` diagnostics. Disks are raw. A workspace overlay and an exported standalone image
are copy-on-write clones made with `clonefile(2)`, so the base and the instance directory must be
on one APFS volume; across volumes the clone fails with `EXDEV` and nothing is created. There is
no fallback to copying (macOS `cp -c` silently copies onto a volume that cannot clone, which is why
it is not used).

**Configuration.**

```json
"backend": { "kind": "vz", "helper": "/absolute/path/to/nestlet-vz-helper" }
```

or `BackendConfig::Vz { helper }` in Rust, or `backend: { kind: 'vz', helper }` in the TypeScript
client. The host accepts it only on macOS aarch64 with an absolute, executable helper; otherwise it
fails before creating anything. The assets must be aarch64 ones (`Image`, an initramfs, raw disks):
the [aarch64 fixture](../../crates/nestlet-runtime/tests/fixtures/aarch64/README.md) builds them
on Linux.

**Build and sign the helper.** On macOS 13 or later with Swift, `bash helpers/vz/build.sh` builds
it and signs it ad hoc with the `com.apple.security.virtualization` entitlement
(`codesign --force --sign - --entitlements helpers/vz/entitlements.plist <helper>`). Without the
entitlement the framework refuses to start and the helper says so on stderr.

**What it does not do.** It declares no user network and no host forwards, so requests for them
fail before any instance resource exists. There is no state save or restore. macOS guests are a
separate, experimental mode described in [macOS guests](../macos/README.md).

**Conformance.** `NESTLET_TEST_BACKEND=vz` selects it. It needs `NESTLET_VZ_HELPER` (the signed
helper), the aarch64 fixture directory in `NESTLET_CONTROL_SMOKE_FIXTURE` (and
`NESTLET_QEMU_SMOKE_FIXTURE` for the readiness case), its `nestlet-oci-prepare` in
`NESTLET_OCI_HELPER`, and `NESTLET_OCI_FIXTURE` pointing at an arm64 OCI fixture built on Linux
with `NESTLET_OCI_ARCH=arm64 bash crates/nestlet-runtime/tests/fixtures/oci/build.sh <dir>`.
`mkfs.ext4` and `debugfs` must be on `PATH` (`brew install e2fsprogs`; they live in its
`sbin`). On any other host, or without the helper, selection fails at once naming the missing
prerequisite. Network and forwarding cases are skipped for the missing capability, and so is
`guest_oci_preparation`, which declares network capabilities. Setting `NESTLET_VZ_MACOS_BUNDLE` to a
sealed bundle directory selects the macOS guest instead: the three `macos_*` cases run, and every
case that needs a Linux fixture, a workspace disk, OCI or the network is reported as skipped with
that capability. The run prints the bundle digest, the recorded guest build and the agent digest.

**Evidence.** Only runs that happened are listed. Hardware runs: MacBook Pro, Apple M5, macOS 27.2.1,
helper built with Swift 6.4.2, aarch64 fixture built on Linux x86-64 (hashes in its README).

| What | Where | Result |
| --- | --- | --- |
| Boot to the readiness message through the named port (Image format, `hvc0` boot console, port visible to the agent) | Virtualization.framework | pass, about 0.8 s |
| `guest_ready_and_owned_cleanup`, `guest_control`, `guest_process_execution`, `workspace_exec`, `workspace_disk`, `consumer_api` (OCI preparation with raw clones, start, run) | `NESTLET_TEST_BACKEND=vz` | pass, 5 consecutive full runs |
| `clonefile(2)` clones independent, never overwrites; refused across volumes (`EXDEV`, no file created) | APFS, and an ExFAT volume | pass |
| Helper flag parsing, 5 unit tests | Swift on macOS and on Linux | pass |
| Network, forwarding and `guest_oci_preparation` cases | VZ declares no network | skipped by capability |
| Fixture boots to readiness under emulation | QEMU TCG `virt`, Linux x86-64 | pass |
| Other macOS versions, other Macs, performance, isolation, macOS guests | none | not run |

What the hardware runs changed (each was a defect found only there): the guest agent hung about
half of the time after readiness because the virtio console reports a hang-up before the host
side connects and tokio keeps it, so the agent now uses blocking port I/O on threads; the guest
needs an entropy device or the agent's workspace start fails on `getrandom`; the arm64 kernel needs
`CONNECTOR` and `PROC_EVENTS` for workspaces; Virtualization.framework refuses a raw image whose
size is not a multiple of 512 bytes, so input disks are whole MiB; and a clone of a read-only cache
entry must be made writable.

## Host gRPC wire contract

The [host proto](../../api/nestlet/host/v1/workspaces.proto) defines
`nestlet.host.v1.WorkspacesService`. The runtime build generates the server bindings
and `nestlet.host.v1.bin` descriptor with the repository's pinned `protoc`.
The guest agent uses the separate `nestlet.control.v3` protocol. Upgrade the
host with a matching agent, initramfs and preparation helper; v1/v2 guests
still report boot readiness but cannot enable control with a v3 host. Drain
active workspaces before replacing the host. To roll back, restore the older
host together with its matching guest assets. Existing cache entries stay
immutable; changed guest asset bytes select a different cache key.

Launch one host per session with `cargo run --locked -p nestlet-runtime
--bin nestlet-host -- /absolute/path/to/host.json`. Its configuration is a
JSON object with these fields:

| Field | Value |
| --- | --- |
| `socket` | Absolute socket path in an existing caller-owned `0700` directory. The socket is `0600`; an existing socket is never replaced. |
| `assets` | Absolute paths: `kernel`, `initramfs`, `boot_image`, `blank_disk`, `cache_dir`; optional `mkfs_ext4` path overrides `PATH`. |
| `backend` | Required object. `{"kind": "qemu"}` with optional absolute `qemu` and `qemu_img` paths that override `PATH`, or `{"kind": "vz", "helper": "<absolute path>"}` (macOS aarch64 only), optionally with `"guest": "macos"` and an absolute `"bundle"` directory (see [macOS guests](../macos/README.md); `guest` defaults to `linux` and a bundle is only valid with `macos`). Unknown fields are rejected. |
| `images` | Nonempty object mapping image IDs to absolute local OCI layout directories. |
| `lease_ms` | Optional, default 3000. Workspace lease lifetime, 1,000–300,000 ms. For machines it is the grace a machine without an owner stream gets (from its creation or last change, and after its owner's stream ends); the host pings idle connections every `lease_ms / 2` and drops one that does not answer within `lease_ms / 2`. `machine_lease_ms` of `Negotiate` reports the resulting bound on how long a machine outlives its owner: both keepalive terms, the grace and one sweep (at most 250 ms). |
| `max_records` | Optional, default 128. Total distinct workspace IDs admitted during this host's lifetime, 1–1,024. |
| `max_active` | Optional, default 16. Concurrent unreleased workspaces, 1–64 and no greater than `max_records`. |
| `foreground_guest_statistics` | Optional boolean, default `false`. For trusted foreground workloads on a compatible guest, expose read-only guest CPU and memory statistics for tools such as `top` and `htop`. Does not affect unary workspaces or enable network access. |

`CreateWorkspace` reserves an ID and begins preparation. `GetWorkspace` distinguishes workload
acknowledgement from application readiness; probe HTTP separately. Renew during
preparation as well as execution. If a call is cancelled or times out, send
`ReleaseWorkspace` with the same workspace ID and an independent deadline. A completed
RPC is not proof of cleanup: wait for `RELEASED`. If cleanup fails, `ReleaseWorkspace`
retries it and status preserves the original failure separately.

A released or expired lease can fence startup and prevent endpoint publication
while synchronous preparation settles; it does not interrupt that step
immediately. A QEMU host-port collision is a start failure, not a successful
forward. The launcher owns the socket directory: release workspaces before
stopping the host process and remove the private directory afterwards. A crash
or forced stop of the host itself is not covered by lease expiry.

To exercise just unary gRPC from Bun to a Rust test server on a Unix socket,
run from the repository root:

```sh
cargo test --locked -p nestlet-runtime --test host_grpc bun_inspects_over_unix_socket -- --ignored
```

This needs Bun on `PATH` and `protoc` 36.2 (or `PROTOC`). It does not boot QEMU,
test host leases, or exercise the production launcher.

For the real host smoke, use the [control fixture](../../crates/nestlet-runtime/tests/fixtures/control/README.md)
and rebuild the static preparation helper as in the
[OCI preparation smoke](#guest-oci-preparation). With QEMU/KVM available:

```sh
NESTLET_CONTROL_SMOKE_FIXTURE=/absolute/path/to/control-fixture \
NESTLET_OCI_HELPER=/absolute/path/to/static/nestlet-oci-prepare \
  cargo test --locked -p nestlet-runtime --test host_grpc \
    real_qemu_host_grpc -- --ignored --nocapture
```

The test launches `nestlet-host`, gates preparation while a lease expires, and
exercises two concurrent workspaces from the same cached image through distinct
HTTP endpoints. A successful release removes the workspace and its forwarding
listener, not the shared cache.

### Foreground workspaces and inventory

The local host socket supports the additive `WorkspacesService.AttachWorkspace` and `WorkspacesService.ListWorkspaces` RPCs. `AttachWorkspace` creates one workspace for the caller's UUID, without a TCP forward. Send a `Start` input with explicit image and argv before input bytes, EOF or resize. The host renews the lease while the attachment is alive. Send an explicit `eof: true` to end stdin while keeping the gRPC request stream open; closing the attachment initiates release. A UUID cannot be attached twice. An exit event confirms guest completion, not disposal; use `Inspect` to confirm `RELEASED`.

An initial terminal size enables a real guest PTY. Terminal output is then combined; resize updates that terminal and Ctrl-C has guest terminal semantics. A PTY cannot half-close its input: explicit EOF sends ASCII EOT, interpreted by the guest line discipline in canonical mode and delivered as a byte in raw mode. Without a PTY, stdout and stderr stay separate, and EOF closes the stdin pipe. Foreground execution requires a matching guest agent that advertises the capability. Existing unary workspaces still work with older guests.

`AttachWorkspace` is disconnected by default. An explicit network opt-in (an API caller's request; the CLI now uses machines, see [Migrating the CLI from workspaces to machines](#migrating-the-cli-from-workspaces-to-machines)) attaches the QEMU user-mode NIC with no host forwarding. A compatible guest configures the NIC and resolver. The host acknowledges the mode on `Started`; a CLI that requested networking fails and releases the workspace if an older host does not acknowledge it. This is not a DNS or egress policy: an opted-in guest may reach host and LAN services, and DNS or remote applications can still be unavailable.

`ListWorkspaces` returns a snapshot of the workspace IDs, image IDs and states on this host, in ID order, one page at a time (`page_size` 0 selects 100, at most 1000; follow `next_page_token` until it is empty). It does not expose arguments or environment. Released records are omitted; workspaces awaiting cleanup or with failed cleanup remain visible.

For the opt-in foreground smoke, build a matching static `nestlet-agent` using the [control fixture build instructions](../../crates/nestlet-runtime/tests/fixtures/control/README.md) and supply it with the original fixture and matching static OCI helper:

```sh
NESTLET_CONTROL_SMOKE_FIXTURE=/absolute/path/to/control-fixture \
NESTLET_FOREGROUND_AGENT=/absolute/path/to/static/nestlet-agent \
NESTLET_OCI_HELPER=/absolute/path/to/static/nestlet-oci-prepare \
  cargo test --locked -p nestlet-runtime --test host_grpc \
    real_qemu_foreground_attach -- --ignored --nocapture
```

The smoke exercises a real guest terminal, piped input, independent inventory and release after a client disconnects without reading output.

The native CLI smoke uses the same inputs plus `NESTLET_CLI_SMOKE_SHELL`, an absolute path to a trusted static BusyBox binary with the `sh`, `nslookup` and `wget` applets. The fixture makes them available through `/bin/sh` and `/bin/busybox` in the local OCI image. With those variables set, run:

```sh
cargo test --locked -p nestlet-runtime --test host_grpc \
  real_qemu_native_cli -- --ignored --nocapture
```

This runs the default shell in a local PTY, lists it from a second terminal and checks resize, Ctrl-C, exit, cancellation and restoration of terminal settings. It also checks OCI-default and explicit commands, empty inventory and an unreachable host. The same smoke exercises DNS and HTTP against controlled host endpoints with `--network`, confirms that no port is forwarded and checks that a subsequent run remains offline.

For a Debian smoke against the configured repositories, use `nestlet run --network debian /usr/bin/apt-get -o APT::Update::Error-Mode=any update`. The writable guest disk must fit both the image and the downloaded package indexes. The small test fixture disk is not sized for Debian package management.

### Migrating the CLI from workspaces to machines

`nestlet run` and `nestlet ps` (alias `nestlet list`) no longer use `WorkspacesService`; they use `nestlet.machines.v1.MachinesService` on the same local socket. Arguments, exit codes, standard streams, PTY handling, signals and error messages are unchanged. `WorkspacesService` is still served by the host for other callers.

- `nestlet run [-i|-t|-it] [--network] IMAGE [COMMAND...]` creates a machine from the configured (local catalog) image `IMAGE` with `CreateMachine` (stream ownership, offline unless `--network`), keeps it alive with `OwnMachine`, runs the command with `RunMachineProcess` (stdin, EOF, PTY size and resize), and ends with `DeleteMachine` on exit, error, Ctrl-C or `SIGTERM`/`SIGHUP`. The exit code is the process's code, or 128 plus its signal.
- `--network` asks for the `nat` network (QEMU user-mode NIC, no forward). The CLI first reads `NegotiateCapabilities` and refuses to continue unless `nat_network` is set, with `host did not acknowledge networking; update the host and retry`.
- `nestlet ps` lists machines with `ListMachines`, following `next_page_token`. Columns are `MACHINE ID`, `IMAGE` (the machine's image digest) and `STATE` (`running`, `stopped`, `cleanup_failed`, or `unknown`). Destroyed machines are omitted, as released workspaces were. `ps` therefore also shows machines created by other clients of the host, not only CLI runs.
- `--network` also needs `"nat": true` in the host's `system` section; without it the machine is refused with `nat network is not available`.
- With `foreground_guest_statistics` enabled, the command of an image machine runs in the same isolated guest PID namespace as a workspace command did (the shell is PID 2 and PID 1's root is not visible). A guest agent without `guest_statistics` refuses the run.
- The host must serve machines (a `system` section in its configuration) and a guest agent with the `machine_process` capability. A host without machines now refuses `nestlet run` even if it still serves workspaces.

Operator steps:

1. Upgrade the host first, then the CLI. Check that `NegotiateCapabilities` reports `machine_process` (and `nat_network` if anyone uses `--network`).
2. Run `nestlet run IMAGE /bin/true` and `nestlet ps`; the machine must not remain listed after the command ends.
3. Update scripts that parse the `ps` header (`WORKSPACE ID` is now `MACHINE ID`) or the image column.

Rollback: install the previous `nestlet` binary. There is no switch or compatibility mode in the CLI. The host keeps serving the workspace API, so the previous binary works against it without host changes. A machine left behind by a CLI killed with `SIGKILL` is reclaimed by the host after its ownership grace expires.

## Host fault injection (test builds only)

Cleanup states that a real QEMU and a real guest agent do not produce on demand (a VM that ignores its termination, a process stop the guest does not confirm, a failing or stalled cleanup step) are reached with a separate host binary, built with the `fault-injection` Cargo feature of `nestlet-runtime`. It is for tests only: the feature is off by default, no other feature enables it, and it is never part of a release build.

```sh
cargo build -p nestlet-runtime --features fault-injection --bin nestlet-host
NESTLET_FAULT_HOST_BIN=$PWD/target/debug/nestlet-host   # for the SDK conformance runners
cargo test -p nestlet-runtime --features fault-injection --test host_grpc real_qemu_fault -- --ignored
```

The binary behaves as the normal host unless the host configuration has a `system.faults` section; with one it prints a warning to stderr at start. A host built without the feature refuses a configuration that has `system.faults` (`fault injection is not compiled into this host`) and exits before it binds its socket, so a configuration written for the fault host cannot silently run against a normal one. Clients cannot enable, see or select faults: no request field, metadata or capability changes.

```json
"faults": {
  "shutdown_timeout_ms": 1500,
  "qemu_terminate": {"mode": "ignore" | "delay", "delay_ms": 5000, "times": 1, "machine_name": "a"},
  "guest_stop":     {"mode": "unconfirmed", "times": 1, "machine_name": "a"},
  "cleanup":        {"step": "processes" | "instance_stop", "mode": "fail" | "delay", "delay_ms": 3000, "times": 1, "machine_name": "a"}
}
```

Every key is optional and unknown keys, modes and steps are refused at start.

- `shutdown_timeout_ms` (100 to 30000) replaces the machine shutdown timeout, so an ignored termination costs seconds.
- `qemu_terminate` wraps the VM process. `ignore` makes the host's termination request not reach it (the existing shutdown timeout then fails the cleanup); `delay` signals it only after `delay_ms` (1 to 600000, required for `delay`, refused for `ignore`).
- `guest_stop` makes the host treat the guest's answer to a process stop as not confirmed, without asking the guest.
- `cleanup` wraps a step of a machine's destroy: `processes` (closing and joining its processes) or `instance_stop` (releasing the VM and its files). `fail` returns an error before touching anything; `delay` stalls the step for `delay_ms` while it holds the machine's resources.
- `times` (at least 1) bounds how often a fault fires, counted per machine and per fault point; then the real code runs. Without it the fault fires every time.
- `machine_name` restricts a fault to machines created with that name; a machine without a name never matches. Without it the fault applies to every machine of the host.

Faults reach machines booted from an image or a system disk, but not the machine a fork boots.

## Backend conformance

The ordinary workspace tests run lifecycle cases with a scripted backend,
without `/dev/kvm`, an external guest fixture, or a guest agent. To see the
case-by-case report:

```sh
rustup run 1.99.1 cargo test --locked -p nestlet-runtime --test conformance \
  lifecycle_conformance -- --exact --nocapture
```

The [real lifecycle smoke](../../README.md#qemu-lifecycle-smoke) runs the same
positive readiness and cleanup checks on a real VM. To run all guest cases,
build the [network-capable control fixture and helper](../../crates/nestlet-runtime/tests/fixtures/control/README.md)
and the [static OCI preparation helper](#build-and-verify-the-preparation-helper).
The DNS tests require isolated mount and network namespaces:

```sh
NESTLET_TEST_BACKEND=qemu \
NESTLET_CONTROL_SMOKE_FIXTURE=/absolute/path/to/network-control-fixture \
NESTLET_NETWORK_HELPER=/absolute/path/to/network-helper \
NESTLET_OCI_HELPER=/absolute/path/to/static/nestlet-oci-prepare \
  bash crates/nestlet-runtime/tests/fixtures/control/test-default-dns.sh guest_conformance
```

`NESTLET_TEST_BACKEND` defaults to `qemu` for opt-in tests; unknown names fail. `vz` is
registered too and needs a Mac (see [VZ backend](#vz-backend-linux-aarch64-guest-on-apple-silicon)).
Register real backends through `tests/conformance/registry.rs` and give their
harness profiles compatible boot and guest fixtures. A case may be skipped only
for a required capability the profile does not declare. Missing prerequisites
for a supported case are failures, not skips. Filtered runs exercise only the
selected case; they are not full conformance evidence.

Real runs print the selected backend, host OS, arch, kernel and VM version,
along with the path and checksum-manifest digest of the fixture. The verified
setup uses Linux 7.3.8-1-cachyos x86-64, QEMU/KVM 11.1.4, and the readiness
and network-capable control fixtures. Host gRPC and CLI use the pinned control
fixture instead. Scripted lifecycle tests do not establish support for any
other backend or guest.

## Boot and control

For the initial VM smoke, follow the [QEMU lifecycle instructions](../../README.md#qemu-lifecycle-smoke). The readiness fixture only boots and stops; use the control fixture for commands.

The smoke is ignored by ordinary workspace tests. Explicitly invoking it without the fixture variable, required files or checksums, `qemu-system-x86_64`, `qemu-img`, `sha256sum`, or accessible `/dev/kvm` fails rather than reporting a pass. It uses KVM and `-cpu host`; the host CPU must support the instructions used by the fixture's statically linked `/init`. Abrupt controller death and cross-process recovery are not covered.

On Linux 7.3.8-1-cachyos x86-64 with QEMU and qemu-img 11.1.4 and Rust 1.99.1, the smoke passed using the fixture identified by the checksums in its instructions. Other hosts, operating systems, accelerators and guest binaries remain unverified.

The [versioned control fixture](../../crates/nestlet-runtime/tests/fixtures/control/README.md) boots the guest agent and provides a controlled executable for process tests. Run `guest_control` or `guest_process_execution` with `--test conformance` and the fixture as documented there.

A successful transition is control readiness only; a transition is attempted once and subsequent calls return an error, not a connection-health result. The runtime owns its control worker and Tokio runtime; callers need not provide one. The synchronous transition can also be called from async code, but blocks that caller until completion or its deadline.

## Local OCI filesystem materialization

The Rust OCI verification and materialization APIs and their limit types now
come from `nestlet-images`. `nestlet-runtime` still owns `Host`, preparation
VMs, workspace startup, and the prepared-disk cache.

The unstable `nestlet-runtime` API can verify a local Linux/amd64 OCI layout
and materialize its filesystem into a new directory without contacting a
registry or running the image's `ENTRYPOINT` or `CMD`:

```rust
use nestlet_runtime::{MaterializeLimits, OciLimits, materialize_oci_layout};

fn prepare() -> Result<(), Box<dyn std::error::Error>> {
    let limits = MaterializeLimits {
        expanded_bytes: 8 * 1024 * 1024 * 1024,
        ..MaterializeLimits::default()
    };
    let image = materialize_oci_layout(
        "/private/input-layout",
        "/private/preparation/image",
        OciLimits::default(),
        limits,
    )?;
    println!("Verified manifest: {}", image.manifest_digest);
    Ok(())
}
```

If an index descriptor omits `platform`, Nestlet checks the manifest and
configuration sizes and digests before using the configuration's platform.
Candidate metadata counts against the same aggregate budget, even for
discarded candidates. Exactly one compatible Linux/amd64 image must remain.

The parent of the destination must be private and exclusively controlled
throughout preparation. The destination must not exist. Layer sizes and
digests are checked on the streams being materialized, including the
uncompressed `diff_id`. A temporary staging directory is cleaned on failure;
if cleanup fails after successful publication, the destination can already
exist even though the call reports an error.

`MaterializeLimits` controls aggregate compressed and expanded bytes, bytes per
file and raw tar entries; `OciLimits` separately controls OCI metadata and blob
budgets. Defaults are documented on the types. Resolved filesystem paths are
limited to 256 components, including the entry name; deeper paths fail with
`OciError::Limit`. The implementation accepts
uncompressed, gzip or zstd layers with regular files, directories, contained
links and OCI whiteouts. Absolute symlink targets refer to the guest root
and are stored as relative paths from the resolved parent, so `readlink`
may return different text. Directories retain sticky and setgid bits, including
group inheritance for new files. Regular files and hard links lose setuid and
setgid bits but retain ordinary permissions. For example, an executable with
mode `4755` becomes `0755`. Programs requiring a set-id transition may not work.
Zstd supports concatenated and skippable
frames; invalid trailing bytes and truncated frames are rejected. The zstd
decoding window limit defaults to 8 MiB and can be set with
`MaterializeLimits::zstd_window_log_max` as log2(bytes), from 10 to 30 (or 31
on 64-bit hosts). Larger windows can increase memory use. GNU long-name and
long-link records and local PAX `path`/`linkpath` are supported. Each metadata
record is limited to 64 KiB by default (including GNU terminating NULs),
configurable with `tar_metadata_bytes`; parsing can retain up to twice this
limit in record buffers and values. The memory kept for entry paths and link
targets across all layers is bounded by `path_bytes` (default 256 MiB,
counting a fixed 128 bytes per entry); exceeding it fails with a limit error
and publishes nothing. Other PAX attributes, including size,
ownership and xattrs, global PAX, mixed GNU/PAX metadata, sparse records,
absolute member names or hardlink sources, special files, other tar extensions,
setuid directories and sticky bits on non-directories are rejected.
Hard links must reference an existing regular file with matching
ownership and normalized mode. Consequently, it does not yet accept every valid OCI image.

The direct `materialize_oci_layout` API runs in the caller's process, requires
Linux `openat2`, and needs sufficient privileges to preserve image ownership.
Do not use it on untrusted archives on the host.

### Guest OCI preparation

`prepare_guest_oci` copies a local OCI layout into a private, bounded ext4
input disk and starts a separately controlled guest with that disk read-only
and a private overlay of the caller's trusted ext4 output base. The guest
runs `/nestlet-oci-prepare` through the existing explicit process control.
It verifies the bytes it actually consumes, applies the layers to `/rootfs`
on the output filesystem, and writes `/nestlet-oci-metadata.json` and
`/nestlet-oci-metadata.size` alongside it before unmounting both disks. The
size file contains the exact serialized JSON size in decimal and is used to
bound its later read. That internal, version-1 JSON object has
`version`, `manifest_digest` (the selected `sha256:…` descriptor) and
`config` (the verified OCI configuration JSON). It preserves configuration,
including Env, WorkingDir and User, but does not apply or execute it. The
metadata serialization is limited to six times `OciLimits::config_bytes`
plus 256 bytes; a write or sync failure prevents publication. This internal
format is not a stable API. Disks prepared before the size file was added
must be prepared again before workspace execution. The host stops and reaps
the VM before publishing the standalone qcow2 output. The layout is never
executed on the host, no registry is contacted, and OCI ENTRYPOINT and CMD
are not run.

The guest must be Linux/amd64, support virtio block, ext4 and `openat2`, run
the version-1 Nestlet control agent with permission to mount filesystems and
preserve numeric ownership, and contain a statically linked
`/nestlet-oci-prepare` built from the same source revision. It uses `/dev/vdb`
for output and `/dev/vdc` for input; those device names and the two
`/nestlet-oci-*` mountpoints must be available. The output base must be an
empty, trusted qcow2 ext4 image and its backing chain must remain unchanged
and accessible until preparation ends. The destination must not exist, must
be on the instance temporary directory's filesystem, and its parent must be
exclusively controlled. This is not a cache, a process root, a security
boundary, or a supported arbitrary guest configuration.

`GuestOciPreparation` takes the layout, output base, destination, local
`mkfs.ext4` executable, `InputLimits`, `OciLimits`, `MaterializeLimits` and a
guest-execution deadline. Each limits type provides `Default`.
`InputLimits` defaults to 16 GiB copied bytes and 1024 SHA-256 blobs. Staging
is a private temporary directory in the destination's parent, or inside the
cache directory for cached preparation. Before copying, the available space
must cover twice the estimated layout file sizes (the staged copy and its copy
in the sparse input disk), plus 64 MiB for filesystem overhead. Layouts that
cannot be estimated or exceed the byte limit are validated during copying.
This estimate is not a reservation; concurrent changes can still exhaust space.
Copying rejects symlinks, non-regular input files and non-lowercase SHA-256 blob names;
guest materialization uses the supplied `OciLimits` and `MaterializeLimits` and
the supported formats described above. For example, with an existing controlled
guest configuration and trusted empty output base:

```rust
use std::{path::Path, time::Duration};
use nestlet_runtime::{
    GuestOciPreparation, InputLimits, MaterializeLimits, OciLimits,
    WorkspaceConfig, prepare_guest_oci,
};

fn prepare(config: WorkspaceConfig) -> Result<(), Box<dyn std::error::Error>> {
    prepare_guest_oci(config, GuestOciPreparation {
        layout: Path::new("/private/layout"),
        output_base: Path::new("/private/empty-ext4.qcow2"),
        destination: Path::new("/private/output.qcow2"),
        mkfs_ext4: Path::new("/usr/bin/mkfs.ext4"),
        input_limits: InputLimits::default(),
        oci_limits: OciLimits::default(),
        materialize_limits: MaterializeLimits { file_bytes: 64 * 1024 * 1024, ..MaterializeLimits::default() },
        execution_timeout: Duration::from_secs(60),
    })?;
    Ok(())
}
```

No host preverification is used as a substitute for guest verification.
Temporary space includes both the bounded copy and an ext4 disk sized from the
copied bytes and blob limit. As with the
workspace export, an error after publication can leave the destination in
place. `GuestOciError` retains an unconfirmed VM or filesystem-builder child;
call `retry_cleanup` until it succeeds. Input cleanup checks the original
directory identity before removal; that check and removal are not atomic, so
the input directory must remain exclusively controlled. Dropping an error
with retained input preserves that directory rather than attempting removal.

#### Reuse a prepared disk

For repeated runs, call `prepare_cached_guest_oci` instead of `prepare_guest_oci`.
Set `destination` to an **existing private cache directory**, not a file. Keep
it separate from the layout and on the same filesystem as the runtime temporary
directory. Use a trusted standalone blank qcow2 disk with no backing chain.
Keep the disk, cache and their parent directories under exclusive control.

```rust
use std::path::Path;
use nestlet_runtime::{
    GuestOciPreparation, Workspace, WorkspaceConfig, prepare_cached_guest_oci,
};

fn start<'a>(
    preparation: WorkspaceConfig,
    execution: WorkspaceConfig,
    request: GuestOciPreparation<'a>,
    cache: &'a Path,
) -> Result<Workspace, Box<dyn std::error::Error>> {
    let base = prepare_cached_guest_oci(
        preparation,
        GuestOciPreparation { destination: cache, ..request },
    )?;
    Ok(Workspace::start_with_workspace_disk(execution, &base)?)
}
```

The returned workspace still needs `enable_control`. To launch multiple
instances of an already verified image, reuse the returned base path with
`start_with_workspace_disk`. Stopping one instance removes its overlay, not
the shared base. There is no automatic eviction. Remove entries manually
only when no preparation or instance can be using them.

- **Every lookup** copies the layout into private staging under `InputLimits`,
  verifies the selected manifest, configuration and layers under `OciLimits`,
  and hashes the blank disk and the preparation guest files. A hit also verifies the cached disk. It avoids
  building the input filesystem, booting a preparation VM and extracting layers.
  It does not skip input validation.
- **Disk integrity** is sealed with Linux fs-verity when the cache's file
  system supports it (for example btrfs, or ext4 with the `verity` feature).
  A hit then reads the kernel's verified digest instead of rehashing the disk,
  and the kernel rejects modified blocks on every later read. Otherwise the
  cache records a SHA-256 over the whole disk and rehashes it on every hit.
  The record names which method applies; an unknown record or a lost seal is
  an invalid entry.
- **Identity** includes the selected manifest digest, Linux/amd64, the disk,
  metadata and permission format versions, the blank disk hash, the contents
  of the preparation guest's kernel, initramfs and boot disk
  (`WorkspaceConfig::kernel`, `initramfs`, `base_image`), and all extraction
  limits. Changing `MaterializeLimits` creates a different key; a tighter
  limit cannot silently reuse a more permissive result. Rebuilding the guest
  or the preparation helper likewise misses the cache once and prepares
  again. These three files must be regular files, not symlinks, and exist on
  every call, hit or miss. `mkfs.ext4` is not part of the key, so a hit still
  needs no preparation tools.
- **Concurrent misses** may duplicate preparation. One complete entry wins
  atomic publication. Other callers verify the winner and discard their
  own staged files. An incomplete, writable or corrupted entry fails lookup
  without repair or replacement. The checksum detects accidental corruption,
  not a writer able to replace both the disk and its checksum.

#### Build and verify the preparation helper

Build the helper in the pinned, offline control-fixture build environment using
the same Rust toolchain, locked dependencies and protoc described in the
[control fixture instructions](../../crates/nestlet-runtime/tests/fixtures/control/README.md):

```sh
RUSTFLAGS='-C target-feature=+crt-static' rustup run 1.99.1 cargo build \
  --locked --offline --release --target x86_64-unknown-linux-gnu \
  -p nestlet-images --bin nestlet-oci-prepare
```

The ignored smoke builds the documented local two-layer OCI fixture, appends
the supplied helper to a private copy of the control initramfs, and checks
whiteout, preserved output and metadata, the absence of the ENTRYPOINT/CMD
sentinel, and rejection of metadata-write failure, configured limits and a
corrupted layer without publication. It needs the control
fixture prerequisites plus the OCI fixture's GCC/static libc, GNU tar and jq,
and `mkfs.ext4` and `debugfs`:

```sh
NESTLET_CONTROL_SMOKE_FIXTURE=/absolute/path/to/control-fixture \
NESTLET_OCI_HELPER=/absolute/path/to/nestlet-oci-prepare \
  rustup run 1.99.1 cargo test -p nestlet-runtime --test conformance \
  guest_oci_preparation --locked --offline -- --ignored --exact --nocapture
```

On Linux 7.3.8-1-cachyos x86-64, this smoke passed with the control fixture at
`/tmp/nestlet-reviewfix.VwUaZlie/a` and a locally built static helper. This
result does not establish isolation, platform support, or complete OCI image
support; the fixture path is temporary.

As a separate building block, `Workspace::start_with_workspace_disk(config,
&workspace_base)` attaches a second virtio disk backed by a private writable
qcow2 overlay. The caller supplies a trusted existing qcow2 filesystem image
and must keep its base and backing chain unchanged and accessible until the
workspace stops. Nestlet does not validate that chain, which may reference
external files. Workspace stop removes only its owned overlay after stopping
QEMU; the supplied base is not removed. As with the existing lifecycle,
cleanup can fail or remain unconfirmed. This attachment is not a security
boundary.

### Explicit execution in a prepared workspace

After attaching a disk produced by `prepare_guest_oci`, enable guest control
and call `Workspace::spawn_workspace` with a `WorkspaceProcessRequest`.
Execution is explicit: neither preparing nor starting the workspace executes
the image's ENTRYPOINT or CMD.

```rust
use std::{io, time::Duration};
use nestlet_runtime::{LogMode, ProcessOutcome, Workspace, WorkspaceProcessRequest};

fn run(workspace: &Workspace) -> io::Result<ProcessOutcome> {
    let process = workspace.spawn_workspace(
        WorkspaceProcessRequest {
            argv: vec!["/workload".into(), "argument".into()],
            cwd: None,
            env: vec![("MODE".into(), "test".into())],
            user: None,
            use_proxy: false,
        },
        LogMode::Ignore,
        Duration::from_secs(10),
    )?;
    Ok(process.wait())
}
```

The caller first invokes `workspace.enable_control(...)`. `argv` is required;
no shell is implied. Image Env, WorkingDir and User provide defaults, and
`env`, `cwd` and `user` override them. User accepts a numeric UID or a name,
optionally followed by a numeric or named group. Names and supplementary
groups are resolved from the image's `/etc/passwd` and `/etc/group`, each
limited to 1 MiB. An explicit group does not add supplementary groups.
With `use_proxy`, image proxy variables take precedence over automatically
injected proxy defaults; explicit environment overrides take precedence over
both, with proxy names compared case-insensitively.

#### Linux environment and DNS

Both preparation and execution mount the workspace disk with `nosuid,nodev`;
these flags are not properties of an exported disk mounted elsewhere.
The controlled agent mounts the workspace ext4 disk from `/dev/vdb` and
executes in its `/rootfs`. This requires guest Linux with `openat2`, the
proc connector (`CONFIG_CONNECTOR` and `CONFIG_PROC_EVENTS`), appropriate
initial namespaces and privileges to subscribe, mount, chroot and set the
requested UID and groups. Confirmation is for the workload's `exec`, not
service availability. Nestlet runs one explicit command per request: it does
not interpret the image's service definition, supervise or restart processes,
or probe ports. A caller that runs a server decides how to establish
availability, for example by waiting for a log line and then making a real
request through a forward. Lost events, observation errors and timeouts leave
the outcome uncertain; an uncertain cleanup is not proof of termination.
The agent brings up guest loopback even without an external NIC. Each workspace
command gets a private mount namespace, a read-only `/dev` containing only
`null`, `zero`, `random` and `urandom`, and read-only `/proc` with
`nosuid,nodev,noexec,hidepid=2,subset=pid`. Global entries such as `/proc/sys`
are absent. This is not a PID namespace: other guest processes may be visible
to the same user or a privileged command. The controlled guest needs `/sys`
for temporary staging, procfs with these options, tmpfs, and permission to
configure loopback, create namespaces and create device nodes.
Missing mountpoint directories are created on the private overlay; symlinks
and non-directories prevent startup. Mounts hide any underlying entries until
the namespace disappears and are not exported with the disk. Empty mountpoint
directories may remain. Boot-guest commands do not receive these mounts.

When `foreground_guest_statistics` is enabled, Attach requires a guest agent
that advertises support for this view. The workspace runs in its own PID
namespace with a private read-only procfs that includes the microVM's global
statistics (`/proc/stat`, `/proc/meminfo`), not the host's. The workload
cannot access the guest agent's processes or remount procfs. This mode is
intended for trusted images and requires guest PID namespaces and
`close_range`. It does not change networking or make changes to an image
persist after exit.

For a workspace disk with networking enabled, `enable_control` prepares DNS
once, before allowing any Nestlet processes: if `/etc/resolv.conf` is absent,
it creates a fallback pointing to QEMU's `10.0.2.3` forwarder. Existing files
and symlinks, including dangling symlinks, are left unchanged; a contained
`/etc` symlink is supported. A preparation failure prevents control and
process spawning. A workload that deletes the file does not cause it to be
regenerated. Without networking no fallback is created. This requires a
trusted, controlled guest with no other actor moving the rootfs or its
ancestors during initialization; it is not protection against arbitrary guest
processes. Networking and application readiness require separate checks.
The size sidecar and disk base are trusted inputs, not an isolation boundary.

#### Workspace integration tests

The controlled workspace filesystem shares the guest's opt-in network. A
separate offline smoke starts a process in a directly constructed ext4 rootfs,
checks host-to-guest forwarding and guest-to-host access, then verifies listener
cleanup. It also checks disabled networking and a forwarding collision. A
controlled DNS server inside the guest verifies that a libc process resolves
using the image's existing `resolv.conf`. This test does not exercise OCI
preparation. It needs the current control fixture, QEMU/KVM, `qemu-img`, static
GCC, `mkfs.ext4` and `sha256sum`:

```sh
NESTLET_CONTROL_SMOKE_FIXTURE=/absolute/path/to/control-fixture \
  rustup run 1.99.1 cargo test -p nestlet-runtime --test conformance \
  workspace_network_offline --locked --offline -- --ignored --exact --nocapture
```

The test reserves an ephemeral host port and releases it before QEMU binds it;
another process can take that port in between.

A separate isolated smoke checks workspace DNS initialization and libc
`getaddrinfo` through QEMU's forwarder using a test-owned DNS server. Build
the network helper as described in the control fixture instructions, then run:

```sh
NESTLET_CONTROL_SMOKE_FIXTURE=/absolute/path/to/current-control-fixture \
NESTLET_NETWORK_HELPER=/absolute/path/to/network-helper \
  bash crates/nestlet-runtime/tests/fixtures/control/test-default-dns.sh workspace_default_dns
```

It requires the namespace and KVM prerequisites described there, plus static
GCC, `mkfs.ext4`, `debugfs`, cpio and gzip. It also checks the generated
resolver survives workspace disk export after the controlled guest syncs and
unmounts it. This verifies only the controlled offline setup, not general DNS
behavior.

The focused, opt-in execution test uses a control fixture built with the
current agent and containing `root/process`, plus QEMU/KVM, `mkfs.ext4`,
`debugfs` and `qemu-img`:

```sh
NESTLET_CONTROL_SMOKE_FIXTURE=/absolute/path/to/control-fixture \
  rustup run 1.99.1 cargo test -p nestlet-runtime --test conformance \
  workspace_exec --locked --offline -- --ignored --exact --nocapture
```

#### Disk attachment and export

The opt-in attachment test uses the checksum-verified control fixture and
creates its own temporary ext4 and qcow2 base plus a modified copy of its
initramfs; it never alters the fixture. It requires accessible KVM, QEMU,
qemu-img, GCC with static libc, bash, cpio, gzip, mkfs.ext4, debugfs and
sha256sum. The test boots two guests, mounts `/dev/vdb` with an explicit probe,
checks private writes, exports one disk, removes access to its base and reads
the exported content, and verifies cleanup and base hashes:

```sh
NESTLET_CONTROL_SMOKE_FIXTURE=/absolute/path/to/fixture \
  rustup run 1.99.1 cargo test -p nestlet-runtime --test conformance \
  workspace_disk --locked --offline -- --ignored --exact --nocapture
```

`Workspace::finish_workspace_disk` first stops and reaps QEMU, then uses
`qemu-img convert` to publish a standalone qcow2 with no backing file and
cleans owned resources. The guest must flush and unmount first. Its destination
must not exist and must be on the same filesystem as the instance directory;
its parent must be exclusively controlled by the caller. If publication
succeeds but cleanup fails, the destination exists: retry `stop`, not export.

This tests a controlled fixture and host only, not OCI preparation or a
security boundary.

## Guest networking

Networking is opt-in in the unstable Rust runtime API. Set `WorkspaceConfig::network`
to `None` for the default disconnected guest, or to `Some(NetworkConfig { forwards })`
to attach QEMU user-mode networking and a virtio NIC. `forwards` may be empty.
Each `TcpForward { host, guest }` uses `std::net::SocketAddrV4`: `host` must
be an IPv4 loopback address, and both ports must be nonzero. `guest` is the
guest's configured IPv4 address and TCP service port. Rules are fixed before
startup; the runtime does not allocate host ports.

```rust
use nestlet_runtime::{NetworkConfig, TcpForward};

let network = NetworkConfig {
    forwards: vec![TcpForward {
        host: "127.0.0.1:18080".parse().unwrap(),
        guest: "10.0.2.15:8080".parse().unwrap(),
    }],
};
// Assign Some(network) to WorkspaceConfig::network before Workspace::start.
```

Validation happens before instance resources are created. QEMU binds the
requested listener itself; no temporary reservation is used. A collision or
other QEMU setup failure fails startup, includes the configured rules and QEMU
diagnostics, and uses the ordinary owned-child cleanup and retry reporting.
After successful guest readiness, `workspace.forwarded_endpoints()` returns
the configured host listeners in rule order. This records successful startup,
not live listener health after QEMU exits, nor guest network or application
readiness. Callers must check their own service separately. `stop()` terminates
the owned QEMU and releases its listeners; an unconfirmed cleanup is an error.

The guest must configure the NIC, address, route and resolver itself. The
controlled network fixture uses `10.0.2.15/24`, gateway `10.0.2.2` and resolver
`10.0.2.3`; other images need their own configuration. User-mode networking
provides connectivity, not a firewall or enforced proxy, and the guest-visible
host may expose host services. IPv6 forwarding, wildcard host binds, automatic
port allocation, Docker and other host platforms are not established here.

Machines booted from system disks (the `nestlet.machines.v1` service; see the [machines guide](../machines/README.md) for installation, ownership, exposure, sensitive artifacts, rollback and migration from leases) can instead attach a
NIC to an administrator-approved bridge, with DHCP or a static IPv4 configuration, or to
user-mode NAT. After guest control is ready the host sends the configuration through
`ConfigureLan` and waits for the guest's confirmation (`network_timeout_ms`, 30 s by
default); every machine read carries the guest's latest observation, and the guest agent
needs `CAPABILITY_LAN_NETWORK`. See the
[system disk fixture](../../crates/nestlet-runtime/tests/fixtures/system-disk/README.md#lan-networking)
for the guest side and the checks run against real guests.

A machine of that service lives while its owner holds a `MachinesService.OwnMachine` stream open; there
is no renew call. The stream sends the machine at once and after each change of its state.
When it ends (the caller cancelled, the process died, or the connection went silent beyond
the HTTP/2 keepalive of the host) the host reclaims the machine like `DeleteMachine`, after the
`lease_ms` grace and the next sweep: it stops the VM first and releases volumes, TAPs,
addresses and disks only once the exit is confirmed, and a termination that fails keeps
them held, reports `CLEANUP_FAILED` and is retried after another grace. A machine nobody
attached to within that grace is reclaimed the same way, so an owner must open the stream
right after `CreateMachine`, `ForkMachine` or `RestoreSnapshot`. A newer `OwnMachine` call for the same machine replaces
the previous owner, whose stream fails with `ABORTED`. Keepalive is HTTP/2 PING on the
host's Unix socket; `tcp_keepalive` does not apply to it.

The controlled fixture reports detected network setup failures using a fixed
serial marker. During startup the runtime discards other serial data and
recognizes that marker, but this cooperative signal is not network readiness:
other guests may not emit it, and an absent `eth0` in the fixture remains
indistinguishable from an intentionally disconnected guest.

The ignored real-QEMU networking tests require the control fixture augmented
with `/network-client`, accessible KVM and QEMU, and available host forwarding
ports 38191–38192. The [fixture instructions](../../crates/nestlet-runtime/tests/fixtures/control/README.md#local-real-guest-network-tests)
give the offline construction recipe, prerequisites, checksums and commands.
The tests own their local servers, collision listener and QEMU children. The
forwarding test checks an absent service, an HTTP guest API, a collision, two
VMs and cleanup. The other test checks controlled DNS, direct and proxied HTTP
and HTTPS, including CA and hostname verification and a negative hostname case.
A TLS `bad certificate` message from the server is expected in that negative
case; the test must still report success.

On Linux 7.3.8-1-cachyos x86-64 with QEMU 11.1.4 and Rust 1.99.1, these
tests and the separate default-resolver test passed with the fixture and hashes
recorded in those instructions. The latter uses private user, network and mount
namespaces, a private loopback DNS server and a private resolver configuration;
it verifies the guest default resolver and QEMU DNS forwarding in that isolated
setup only, without changing host DNS or firewall settings. The Go client
demonstrates cooperative proxy behavior for that client, not arbitrary clients,
compulsory proxying, Docker, general security or other platforms.

### Cooperative proxy settings

Set `WorkspaceConfig::proxy` to `Some(ProxyConfig { http, https, no_proxy })`,
where each field is `Option<String>`, and set `ProcessRequest::use_proxy` to
`true` for each process that should receive them. For example, a proxy bound
on a guest-reachable host interface may be configured as
`http: Some("http://10.0.2.2:3128".into())`; guest `127.0.0.1` refers to
the guest, not the host. Configure host binding and access separately.

For each configured field the runtime adds both conventional uppercase and
lowercase names (`HTTP_PROXY`/`http_proxy`, `HTTPS_PROXY`/`https_proxy`,
`NO_PROXY`/`no_proxy`) unless the explicit process environment contains any
ASCII case variant of that name. In that case it adds neither variant: explicit
entries, including mixed-case names, empty values and duplicates, remain
unchanged and in order. Duplicate exact keys are passed through to the guest;
the agent's environment builder uses the last occurrence. Different-case keys
remain distinct, and applications decide which spelling to honor. Other
environment entries are unchanged. Without opt-in or workspace settings nothing
is injected; host proxy variables are never copied.

Settings are cooperative: applications may ignore them, and they do not
control DNS or arbitrary TCP/UDP traffic. They do not configure a Docker daemon,
registry access, containers or builds; those need separate configuration.
Proxy URLs may contain credentials: configuration and process-request Debug
output hide environment values. When a nonempty proxy environment value is sent
to the agent (including an explicit value), start, stream and stop errors retain
their type and status code but suppress remote diagnostic text, which could
contain partial or encoded credentials. Without such a value, diagnostics are
unchanged. Guest application output and callback errors are not redacted; do
not print credentials there.

## Boot guest processes and logs

The following uses the unstable internal Rust interface, not a stable SDK. Given a workspace already started with `Workspace::start` and the process-capable control fixture, it starts that fixture's `/process hold`, requests its termination and observes the result. The caller still owns the workspace and must explicitly call `workspace.stop()` to report VM cleanup; dropping it is best effort. This function can be placed in a Rust target that depends on `nestlet-runtime` and type-checked without booting a VM.

```rust
use std::{io, time::Duration};
use nestlet_runtime::{LogMode, ProcessOutcome, ProcessRequest, Workspace};

fn run(workspace: &mut Workspace) -> io::Result<ProcessOutcome> {
    workspace.enable_control(Duration::from_secs(10))?;
    let process = workspace.spawn(
        ProcessRequest {
            argv: vec!["/process".into(), "hold".into()],
            cwd: "/".into(),
            env: vec![],
            use_proxy: false,
        },
        LogMode::Inherit,
        Duration::from_secs(10),
    )?;
    if !process.stop(Duration::from_secs(10))? {
        return Err(io::Error::other("guest termination not confirmed"));
    }
    Ok(process.wait())
}
```

`argv` contains the executable and arguments; there is no implicit shell. `cwd` is a nonempty guest directory; the agent clears the inherited environment and supplies only `env`. Guest stdin is null. A successful `spawn` acknowledges a start, not application readiness; invalid executable or directory is rejected. Its timeout bounds the start acknowledgement, not execution: a timeout or transport failure can leave the start outcome uncertain. Control negotiation is also bounded and cannot be retried on the same workspace.

`LogMode::Inherit` (also its default) forwards bytes to the corresponding host stdout and stderr. `Ignore` discards both in the guest. `Callbacks { stdout, stderr }` takes two separately configured `Box<dyn FnMut(&[u8]) -> io::Result<()> + Send>` sinks, installed before start. They receive arbitrary bytes in stream order, including non-UTF-8; there is no total ordering between streams. Sink errors or panics produce `OutputFailure` and request best-effort termination. There is no built-in output collector: a callback that collects bytes must impose its own limit and return an error rather than silently truncate.

The guest permits at most 32 registered executions and 32 open process streams, and the host at most 32 simultaneous observations. Guest output frames are at most 8192 bytes and the per-execution event queue has 16 entries plus a reserved terminal event; a full queue causes an output failure and a stop request rather than unbounded buffering. The terminal event follows queued output even if the reader resumes after the execution slot is released, provided the control channel remains connected. An unread stream retains one of the 32 stream slots until it is closed or drained, so new starts can be rejected when all stream slots are occupied. Transport and OS buffers also exist. A slow or blocked callback can delay `wait`, retain an observation slot and prevent that observer from making progress; it is not forcibly interrupted. After the leader exits, a pipe still held open is allowed one second to drain, then output is reported incomplete.

`Process::wait` consumes the handle and has no timeout: `Exited(ExitStatus::Code(n))` or `Exited(ExitStatus::Signal(n))` confirms the reported exit and completed output delivery, while `OutputFailure` and `Uncertain` do not. In particular, loss of the control stream does not invent an exit status. Dropping an un-waited handle abandons observation and requests a best-effort stop with a five-second RPC deadline; it does not confirm termination. An output failure similarly does not confirm that the process stopped.

`Process::stop(timeout)` is synchronous and requests termination only of that execution. `Ok(true)` confirms that the guest reaped its group leader and group signalling reported no errors; `Ok(false)`, timeout, concurrent stop or transport error does not establish termination. The guest starts each execution in a separate guest process group and sends SIGTERM. It sends SIGKILL after one second only while another live process remains in the group, so a leader that exits on SIGTERM does not delay `stop`. The leader stays unreaped until after the final signal. This does not prove that every descendant has disappeared: descendants can leave the group or remain in uninterruptible sleep. Calling `stop` does not replace `wait` for the output and exit outcome.

## Lifecycle limits

The runtime does not manage containers, recover instances after a controller crash, or provide a stable SDK. Shutdown forcibly terminates the owned guest; its writable overlay is disposable. A cleanup timeout reports incomplete cleanup and retains state for a retry rather than claiming success.

Instance directories require exclusive use: external processes must not rename, replace or modify them during their lifecycle. Cleanup checks the directory's identity before removal and reports a mismatch instead of deleting a previously substituted directory. That check and removal are not atomic; it does not prevent a concurrent external substitution after the check.
