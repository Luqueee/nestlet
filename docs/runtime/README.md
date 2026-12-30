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
A [Windows host](#windows-host) uses the QEMU backend with the Windows Hypervisor Platform.
The host selects one backend for both OCI preparation and normal workspaces. Offline
remains the default. The runtime validates platform, networking and machine
resources before creating instance files. The low-level Rust `WorkspaceConfig`
takes an `Arc<dyn Backend>`, a `Platform`, and `MachineResources` (1 vCPU and
256 MiB with `MachineResources::default()`). `Resources::prepare` now takes the
backend's disk store instead of the `qemu-img` executable. The host service
keeps the CPU and memory defaults.

**Migrating an existing launcher:** the `host.json` of the version that introduced `backend` is superseded by the optional, flat configuration below: `backend` is optional (default QEMU), `assets` and `system` are removed (see "Removed fields" under the field table). In TypeScript the `host` option of `createNestletClient` is gone; in Go `Launch` and `HostConfig` are replaced by `Connect`. For low-level Rust callers, replace the individual QEMU tool paths in `WorkspaceConfig` with `Arc::new(QemuBackend::new(qemu, qemu_img))`. Neither gRPC wire changes.

## VZ backend (Linux aarch64 guest on Apple Silicon)

**Status: experimental; run on one Mac.** The `vz` backend runs a Linux aarch64 guest on
Virtualization.framework. It is the backend of a [macOS host](#macos-host). It has been exercised on
a single machine (MacBook Pro, Apple M5, macOS 27.2.1) and nowhere else; the evidence table lists
exactly what ran. It makes no claim about other macOS versions, performance or isolation.

**How it works.** The runtime starts one signed `nestlet-vz-helper` process per machine
([`helpers/vz`](../../helpers/vz/README.md)). The helper takes flags only, boots the kernel and
initramfs directly, attaches the disks as virtio block devices in order, an entropy device, and
connects the guest's `nestlet.control` console port to the runtime's control socket byte for byte,
so the readiness bytes and control protocol are the same as with QEMU. With networking, the helper
gives the guest a network device whose frames go through an inherited socket to a `nestlet-net`
process ([`helpers/net`](../../helpers/net/README.md)), which provides NAT, DNS and the loopback
forwards. The helper's exit is the machine's exit and killing it stops the VM. The helper and
`nestlet-net` also exit when the runtime that started them is gone. The helper's stderr (including
the guest's boot console) is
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
client. `nestletd` on macOS uses it without configuration, with the helper beside its own program.
The host accepts it only on macOS aarch64 with an absolute, executable helper; otherwise it
fails before creating anything. The assets must be aarch64 ones (`Image`, an initramfs, raw disks):
`bun run guest:build --arch aarch64` builds those of a release, and the
[aarch64 fixture](../../crates/nestlet-runtime/tests/fixtures/aarch64/README.md) those of the
conformance suite, both on Linux.

**Build and sign the helper.** On macOS 13 or later with Swift, `bash helpers/vz/build.sh` builds
it and signs it ad hoc with the `com.apple.security.virtualization` entitlement
(`codesign --force --sign - --entitlements helpers/vz/entitlements.plist <helper>`). Without the
entitlement the framework refuses to start and the helper says so on stderr.

**What it does not do.** There is no state save or restore, no shared directory, no bridge and no
system disk. Without a `nestlet-net` it declares no user network and no host forwards either, so
requests for them fail before any instance resource exists. macOS guests are a
separate, experimental mode described in [macOS guests](../macos/README.md).

**Conformance.** `NESTLET_TEST_BACKEND=vz` selects it. It needs `NESTLET_VZ_HELPER` (the signed
helper), the aarch64 fixture directory in `NESTLET_CONTROL_SMOKE_FIXTURE` (and
`NESTLET_QEMU_SMOKE_FIXTURE` for the readiness case), its `nestlet-oci-prepare` in
`NESTLET_OCI_HELPER`, and `NESTLET_OCI_FIXTURE` pointing at an arm64 OCI fixture built on Linux
with `NESTLET_OCI_ARCH=arm64 bash crates/nestlet-runtime/tests/fixtures/oci/build.sh <dir>`.
`debugfs` must be on `PATH` (`brew install e2fsprogs`; it lives in its `sbin`), and an `mke2fs`
beside the test program, where the runtime looks for it on macOS. Set `TMPDIR` to a short directory
under `/private/tmp`: the default one is too long for the sockets of some cases. On any other host,
or without the helper, selection fails at once naming the missing
prerequisite. Network and forwarding cases run when `NESTLET_TEST_NETWORK_HELPER` names a
`nestlet-net`, and are skipped otherwise. Five cases reach a server of the test on the host's
loopback, which `nestlet-net` never allows, so they are skipped with it: `workspace_network_offline`,
`workspace_default_dns`, `local_dns_http_https_and_proxy`, `default_dns_forwarder` and
`guest_oci_preparation`. Setting `NESTLET_VZ_MACOS_BUNDLE` to a
sealed bundle directory selects the macOS guest instead: the three `macos_*` cases run, and every
case that needs a Linux fixture, a workspace disk, OCI or the network is reported as skipped with
that capability. The run prints the bundle digest, the recorded guest build and the agent digest.

On Windows the suite runs with `NESTLET_TEST_BACKEND=qemu` on x86-64 fixtures built on Linux, among
them a `disk-probe` in the control fixture, `NESTLET_OCI_FIXTURE` and `NESTLET_TEST_NETWORK_HELPER`.
It needs `sha256sum`, `cp`, `mkfs.ext4.exe` and `debugfs` on `PATH` (Cygwin has them), and an
`mke2fs.exe` beside the test program.

**Evidence.** Only runs that happened are listed. Hardware runs: MacBook Pro, Apple M5, macOS 27.2.1,
helper built with Swift 6.4.2 (the run with networking, Swift 6.4.4), aarch64 fixture built on Linux
x86-64 (hashes in its README). The runs of the whole host are in
[Conformance evidence](conformance-evidence.md#recorded-run-of-the-macos-host-2026-12-24).

| What | Where | Result |
| --- | --- | --- |
| Boot to the readiness message through the named port (Image format, `hvc0` boot console, port visible to the agent) | Virtualization.framework | pass, about 0.8 s |
| `guest_ready_and_owned_cleanup`, `guest_control`, `guest_process_execution`, `workspace_exec`, `workspace_disk`, `consumer_api` (OCI preparation with raw clones, start, run) | `NESTLET_TEST_BACKEND=vz` | pass, 5 consecutive full runs |
| `clonefile(2)` clones independent, never overwrites; refused across volumes (`EXDEV`, no file created) | APFS, and an ExFAT volume | pass |
| Helper flag parsing, unit tests | Swift on macOS and on Linux | pass |
| The same cases and `forwarding_collision_and_isolation`, with `NESTLET_TEST_NETWORK_HELPER` | `NESTLET_TEST_BACKEND=vz`, 2026-12-24 | pass; the five cases that need the host's loopback and the three macOS guest cases skipped |
| Fixture boots to readiness under emulation | QEMU TCG `virt`, Linux x86-64 | pass |
| Other macOS versions, other Macs, isolation | none | not run |

The Windows runs are in [Conformance evidence](conformance-evidence.md#recorded-run-of-the-windows-host-2026-12-24).

What the hardware runs changed (each was a defect found only there): the guest agent hung about
half of the time after readiness because the virtio console reports a hang-up before the host
side connects and tokio keeps it, so the agent now uses blocking port I/O on threads; the guest
needs an entropy device or the agent's workspace start fails on `getrandom`; the arm64 kernel needs
`CONNECTOR` and `PROC_EVENTS` for workspaces; Virtualization.framework refuses a raw image whose
size is not a multiple of 512 bytes, so input disks are whole MiB; and a clone of a read-only cache
entry must be made writable.

## Host gRPC wire contract

The [machines protos](../../api/nestlet/machines/v1) define
`nestlet.machines.v1.MachinesService`, the host's only service. The runtime build generates the server bindings
and the `nestlet.machines.v1.bin` descriptor with the repository's pinned `protoc`.
The guest agent uses the separate `nestlet.control.v3` protocol. Upgrade the
host with a matching agent, initramfs and preparation helper; v1/v2 guests
still report boot readiness but cannot enable control with a v3 host. Drain
active machines before replacing the host. To roll back, restore the older
host together with its matching guest assets. Existing cache entries stay
immutable; changed guest asset bytes select a different cache key.

Run a host with `nestletd [CONFIG.json]` (or `cargo run --locked -p nestlet-runtime --bin nestletd`). `nestletd --version` prints its version, which names its guest assets (below). `nestletd --state-version` prints the version of the state database it writes; a host refuses a database with a higher one. The configuration is optional: with no argument the host reads `NESTLET_CONFIG`, else `$XDG_CONFIG_HOME/nestlet/host.json` (`$HOME/.config` when unset), else it runs on the defaults. A file that exists is strict: it is a JSON object of at most 64 KiB, and unknown fields are rejected. Every field is optional:

| Field | Default |
| --- | --- |
| `socket` | `$XDG_RUNTIME_DIR/nestlet/host.sock` (the host creates the missing `nestlet/` directory `0700`). An explicit path must be absolute, in an existing caller-owned `0700` directory; the socket is `0600` and an existing socket is never replaced. Ignored under `--managed`, where the supervisor chooses it. |
| `backend` | `{"kind": "qemu"}`: QEMU from `PATH`, with optional absolute `qemu` and `qemu_img` overrides. `{"kind": "vz", "helper": "<absolute path>"}` (macOS aarch64 only), optionally with `"guest": "macos"` and an absolute `"bundle"` directory (see [macOS guests](../macos/README.md)). On macOS the default is `vz` with the helper beside `nestletd`, and its [machines](#macos-host) have limits. With `"guest": "macos"` a host serves no machines. Unknown fields are rejected. |
| `firmware` | OVMF found in the distribution paths below; `{"code": ..., "vars_template": ...}` (absolute) overrides it for unusual layouts. |
| `store` | `$XDG_STATE_HOME/nestlet/store` (`$HOME/.local/state` when unset), created `0700`: system disks, volumes, image catalog, disk snapshots, build cache, kept machines (`machines/`) and `nestlet.db`. |
| `cache_dir` | `$XDG_STATE_HOME/nestlet/cache`, created `0700`: the shared guest image cache. Image preparation runs in `.run` inside it, so publishing never crosses file systems whatever `TMPDIR` is. |
| `mkfs_ext4` | `mkfs.ext4` from `PATH`, then `/usr/sbin` and `/sbin` (a Debian user's `PATH` omits them); `debugfs` is searched the same way. |
| `bridges`, `default_bridge` | none; `default_bridge` must be one of `bridges`. |
| `nat` | `true`: a machine that asks for user-mode NAT (`nestlet run --network`) gets it; `"nat": false` forbids it. It also needs `passt` (`passt` overrides its path). Machines start offline unless their plan asks for NAT. |
| `max_machines` | 4 (1–64). |
| `max_archive_bytes` | the image archive limit (`ImageLimits`). Directory volumes have no Nestlet size quota. |
| `registries` | Docker Hub, anonymous. A list replaces it (list `docker.io` too to keep it); an empty list turns pulling off. |
| `build` | absent: the host does not build. `{ "disk_id": ..., "networks": [...], ... }` enables builds. |
| `lease_ms` | 3000, 1,000–300,000 ms. The grace a machine without an owner stream gets (from its creation or last change, and after its owner's stream ends); the host pings idle connections every `lease_ms / 2` and drops one that does not answer within `lease_ms / 2`. `machine_lease_ms` of `Negotiate` reports the resulting bound on how long a machine outlives its owner: both keepalive terms, the grace and one sweep (at most 250 ms). |
| `foreground_guest_statistics` | `false`. For trusted foreground workloads on a compatible guest, expose read-only guest CPU and memory statistics for tools such as `top` and `htop` to the command of an image machine. Does not enable network access. |
| `faults` | absent. Test builds only (see below). |

`nestlet.db` in the store is a SQLite database shared by every host process that uses the store. It needs a local file system (WAL). The host refuses a damaged database or one written by a newer host. It also refuses to upgrade a registry that still contains image-backed volumes; their records and files are preserved. Resolve those volumes before upgrading. Directory-volume data stays in its registered host directory; deleting the registry does not delete external directories.

The machine service is always on. Removed fields fail the load with the replacement named: `assets` (``removed field `assets`: guest assets are resolved from the install location (`nestlet daemon install`, `$XDG_DATA_HOME/nestlet/guest/<version>/`); delete the field``), `system` (``removed field `system`: move its fields (`store`, `firmware`, `bridges`, ...) to the top level``) `images` (``removed field `images`: use the image catalog``; images are pulled, loaded with `LoadImage` or built into the machine catalog), and `default_image`/`default_shell` (the CLI no longer reads this file: bare `nestlet run` is `alpine` and `/bin/sh`; pass the image and command to use anything else). Nothing is reinterpreted silently.

**Guest assets** are the files of one directory, for this host's version `<version>`: `kernel`, `initramfs.cpio.gz`, `boot.qcow2`, `blank.qcow2` and, on Linux and Windows, `qboot.rom`. The host takes the first directory, in this order, that holds all of them: `$XDG_DATA_HOME/nestlet/guest/<version>/` (`$HOME/.local/share` when unset), then `<directory of the binary>/../share/nestlet/guest/<version>/`. There is no option that names an asset path. A host that finds none fails naming `nestlet daemon install` and every directory it searched. Tests and the rig lay a prepared guest out like an install and point `XDG_DATA_HOME` at it.

**Guest kernel.** The x86-64 kernel leaves out drivers for hardware that a machine never has: IDE, SATA and SCSI disks, USB, sound, graphics, physical and wireless network cards, keyboards, mice and laptop power management. A guest therefore cannot mount ISO 9660 images, use iSCSI, or have MD RAID arrays assembled at boot. The host boots the kernel of an image machine with `quiet`: kernel errors and panics reach the boot console, informational messages do not, and `dmesg` in the guest has all of them.

**Firmware.** On Linux, machines that start directly from the guest kernel (image machines) use [qboot](https://github.com/bonzini/qboot), the `qboot.rom` of the guest assets; machines with a system disk use the host's OVMF. OVMF is searched, first complete pair wins, in `/usr/share/edk2/x64/OVMF_CODE.4m.fd` + `OVMF_VARS.4m.fd`, `/usr/share/edk2/x64/OVMF_{CODE,VARS}.fd`, `/usr/share/edk2/ovmf/OVMF_{CODE,VARS}.fd`, `/usr/share/OVMF/OVMF_{CODE,VARS}_4M.fd`, `/usr/share/OVMF/OVMF_{CODE,VARS}.fd`, `/usr/share/edk2-ovmf/x64/OVMF_{CODE,VARS}.fd`, `/usr/share/edk2-ovmf/OVMF_{CODE,VARS}.fd`, `/usr/share/qemu/OVMF_{CODE,VARS}.fd` and `/usr/share/qemu/edk2-x86_64-code.fd` + `edk2-i386-vars.fd`. When none exists the host fails naming the paths searched and the `firmware` override.

**Engine.** `nestletd --engine DIR` (or `NESTLET_ENGINE=DIR`; also with `--managed`) runs the host from an engine directory (`bin/`, `firmware/`, `guest/`, see [development](../development/README.md#the-engine)): QEMU, `qemu-img`, passt, `mkfs.ext4`, `debugfs`, the OVMF firmware and the guest assets come from it and from nowhere else, an engine with a file missing is refused at start, and its guest assets must be the ones pinned in the host. A path in `host.json` still wins for a program. `/dev/kvm` access is still needed. The CLI and `nestlet daemon install` do not use an engine. The SDKs carry one for their embedded runtime, which starts no `nestletd`.

**Socket activation and setup.** `nestlet daemon install --user` (no root, rerunnable; a bare `nestlet daemon install` installs the [system host](#system-host)) checks `/dev/kvm` read/write access and finds OVMF and the QEMU tools, installs the guest assets for the CLI's version into `$XDG_DATA_HOME/nestlet/guest/<version>/` and writes `nestletd.socket` and `nestletd.service` to `$XDG_CONFIG_HOME/systemd/user/`, then runs `systemctl --user daemon-reload`, `reset-failed` on whichever unit is failed (a host that failed before setup was finished, e.g. without OVMF, leaves the units rate-limited) and `enable --now nestletd.socket`. It is the only command that downloads assets: each file is fetched over HTTPS from `https://github.com/tinfra-dev/nestlet/releases/download/v<version>/`, must match the size and SHA-256 in `crates/nestlet-runtime/guest-assets.json` (embedded in the binary at build time) and is staged next to the target and renamed into place only when all four match; a mismatch removes the staging directory and leaves a previous installation untouched. `--assets DIR` installs from a local directory instead (verified like a download when the manifest has real digests, accepted and reported `UNVERIFIED` while it holds placeholders); `--no-units` skips systemd; `--linger` runs `loginctl enable-linger` for the current user so the user service survives logout (without privileges; if polkit refuses, setup reports the error and the manual command, and exits nonzero). While the manifest holds placeholders (before the release pipeline publishes assets) setup without `--assets` fails with `no published guest assets for version X; use --assets DIR`. It exits nonzero while a prerequisite (`/dev/kvm`, OVMF, `qemu-system-x86_64`, `qemu-img`, `mkfs.ext4`) is missing, names each with the usual remedy, and prints a `loginctl enable-linger` hint when lingering is off; it never runs `enable-linger`.

```ini
# nestletd.socket
[Unit]
Description=Nestlet host socket

[Socket]
ListenStream=%t/nestlet/host.sock
DirectoryMode=0700
SocketMode=0600

[Install]
WantedBy=sockets.target

# nestletd.service (ExecStart: the nestletd next to the nestlet binary, else the first on PATH)
[Unit]
Description=Nestlet host
Requires=nestletd.socket
After=nestletd.socket

[Service]
ExecStart="/absolute/path/to/nestletd"
KillMode=mixed
TimeoutStopSec=60
```

Given a socket by systemd the host serves on it: it adopts descriptor 3 when `LISTEN_PID` equals its process ID and `LISTEN_FDS` is `1`, requires a listening Unix stream socket (anything else, or a `LISTEN_FDS` other than 0 or 1, fails the start; a `LISTEN_PID` of another process is logged and ignored), sets it close-on-exec and clears the `LISTEN_*` variables so machines' processes never see them. `socket` in the configuration is ignored then, the directory and socket modes are systemd's (`DirectoryMode`, `SocketMode`), and the peer-UID check still closes every other user's connection. A foreground `nestletd` (debugging, systems without systemd) binds the configured or standard socket with the directory 0700 and socket 0600 checks; over an existing socket it fails with `already in use` naming systemd's `nestletd.socket` as one possible holder (it never probes with a connect, which would start the service). The service has no idle exit. Remove it with `systemctl --user disable --now nestletd.socket nestletd.service` and delete the two unit files.

`--managed` (a private host for a parent process, `nestletd --managed --socket <path>`; the current SDKs do not start one) uses the same defaults and the same optional configuration; the supervisor sets `socket` whatever the file says and keeps the lifetime-pipe protocol unchanged. A private host and a daemon of the same user share `$XDG_STATE_HOME/nestlet/` unless `store`/`cache_dir` say otherwise; the store already serializes concurrent hosts.

**Stopping the host.** SIGTERM, SIGINT and SIGHUP make the host stop accepting connections and machine starts (a refused start fails with `UNAVAILABLE`), destroy every machine by the paths a destroy and an expiry take (a start in progress is cut short by ending its VM), and exit 0 once no VM of it is left; it logs what it does on stderr. After 40 s, or on a second signal, it kills the processes that remain and exits nonzero; a cleanup it cannot confirm is logged and also exits nonzero. The service unit has `KillMode=mixed` (systemd signals the host alone, and kills the rest of the cgroup only after `TimeoutStopSec`, 60 s). `--managed` still sweeps its process group as a backstop. A crash or SIGKILL of the host itself is not covered: lease expiry needs the host.

The launcher owns the socket directory: remove the private directory after the host has exited.

### System host

Run `nestlet daemon install` from your user CLI to install a system host. Nestlet verifies the matching release's signed provenance and then requests sudo to install it; `gh` is not required. It never asks sudo to execute the user-writable CLI. A compromised CLI can nevertheless change the commands it asks sudo to run, so proceed only if you trust the CLI you installed. Without an interactive terminal, sudo runs in noninteractive mode and fails if authorization is unavailable.
 
The matching signed release must exist. For a development build without a published release, or when an administrator prefers to provision the CLI separately, a root shell with `curl`, `tar`, `sha256sum` and `gh` can verify and install a chosen release:

```sh
sudo sh -c '
  set -eu
  version=VERSION
  case "$version" in ""|*[!0-9.]*) echo "invalid version" >&2; exit 1;; esac
  work=$(mktemp -d /root/nestlet-release.XXXXXXXX)
  trap '\''rm -rf "$work"'\'' EXIT HUP INT TERM
  cd "$work"
  name="nestlet-$version-x86_64-linux-musl.tar.gz"
  base="https://github.com/tinfra-dev/nestlet/releases/download/v$version"
  curl -fsSLO "$base/$name"
  curl -fsSLO "$base/$name.sha256"
  sha256sum -c "$name.sha256"
  # Releases up to 0.7.9 are signed under the previous owner; use tinfra-dev/nestlet for later ones.
  gh attestation verify "$name" --repo Luqueee/nestlet
  tar -xzf "$name" bin/nestlet bin/nestletd
  install -m 0755 bin/nestlet bin/nestletd /usr/local/bin/
'
sudo /usr/local/bin/nestlet daemon install
```

Replace `VERSION` with the selected release. `gh` must be able to verify its attestation; if any verification fails, the commands stop. A checksum downloaded with the archive checks consistency, not independent authenticity. An administrator-managed package with equivalent trust can provide the binaries instead. The CLI rejects system installation from executable paths writable by unprivileged users; this check cannot establish where those files came from.

### macOS host

Nestlet 0.7.3 and later run a host on Apple Silicon Macs, for the current user and without root. Each machine boots an ARM64 Linux guest on Virtualization.framework. You need nothing from Homebrew: the release archive has every program and the guest files.

The host has run on one Mac, a MacBook Pro with an Apple M5 and macOS 27.2.1 ([what ran](conformance-evidence.md#recorded-run-of-the-macos-host-2026-12-24)). The programs are built for macOS 13 and later, but no other version and no other Mac has been tested. Logging out and restarting the Mac have not been tested either. The installer refuses an Intel Mac.

```sh
curl -fsSL https://github.com/tinfra-dev/nestlet/releases/latest/download/install.sh | sh
nestlet daemon install
nestlet run -it alpine /bin/sh
```

`nestlet daemon install` checks the guest files, registers `nestletd` as a launch agent (`~/Library/LaunchAgents/dev.nestlet.nestletd.plist`), starts it and prints its socket. launchd starts it again at each login, and at most a minute after a crash. A repeated `nestlet daemon install` restarts the host, which stops the running machines. To update, run [`nestlet update`](#updating-on-macos-and-windows).

| Location | Default on macOS |
| --- | --- |
| Socket, `NESTLET_SOCKET` for the SDKs | `~/.local/state/nestlet/run/host.sock` |
| Machines, images and log (`nestletd.log`) | `~/.local/state/nestlet/` |
| Configuration | `~/.config/nestlet/host.json` |
| Programs and guest files | `~/.local/share/nestlet/versions/<version>/` |

The XDG variables move them as on Linux. The host refuses to start when the path of its socket is longer than the 103 bytes macOS allows.

What differs from a Linux host:

- Images are pulled for `linux/arm64`. An image without that platform is refused.
- Shared directories, snapshots, forks, system disks, `build` and bridges are refused before anything is created. The host declares none of them in `NegotiateCapabilities`.
- NAT comes from `nestlet-net`, one process per machine, with the addresses of the Linux host. A machine reaches the internet and your local network, but no address of the Mac's loopback.
- Machines stop when you log out. The ones you kept can be started again after the next login.
- When `nestletd` is killed, the machines that were running end with it, and the next start deletes them, as on Linux. Kept machines that were stopped stay.

### Windows host

Nestlet runs a host on Windows x86-64 for the current user. Each machine boots an x86-64 Linux guest on QEMU with the Windows Hypervisor Platform. The release archive has QEMU, `qemu-img`, `mke2fs`, the network program and the guest files.

The host has been tested on Windows Server 2025 build 26100 in a virtual machine only. Windows 11, physical computers, Windows Terminal and third-party antivirus programs have not been tested. The installer refuses Windows on any other architecture.

Install with this command in PowerShell; releases 0.7.4 and later have a Windows build. Open a new terminal after it, so that `nestlet` is on your `PATH`, then run `nestlet daemon install`.

```powershell
powershell -c "irm https://github.com/tinfra-dev/nestlet/releases/latest/download/install.ps1 | iex"
```

The installer checks the archive against its SHA-256 and installs nothing if it does not match. `nestlet daemon install` checks the program, the guest files and the hypervisor, adds a `nestletd` entry to your `Run` registry key so that the host starts at each sign-in without a window, starts the host and prints its pipe. `nestlet daemon status`, `start`, `stop`, `restart` and `logs` act on it. A repeated `nestlet daemon install` restarts the host, which stops the running machines.

Neither command needs administrator permission. Turning on the Windows Hypervisor Platform does, once. When it is off, `nestlet daemon install` fails with:

```text
the Windows Hypervisor Platform is not enabled: run `Enable-WindowsOptionalFeature -Online -FeatureName HypervisorPlatform` in PowerShell as administrator, then restart Windows; if it is enabled already, turn on virtualization in the firmware settings
```

| Location | Default on Windows |
| --- | --- |
| Pipe, `NESTLET_SOCKET` for the SDKs | `\\.\pipe\nestlet-<SID of your user>` |
| Machines, images and log (`nestletd.log`) | `%LOCALAPPDATA%\nestlet\` |
| Configuration | `%LOCALAPPDATA%\nestlet\host.json` |
| Programs and guest files | `%LOCALAPPDATA%\nestlet\versions\<version>\`, with `%LOCALAPPDATA%\nestlet\bin` on your `PATH` |

To update, run [`nestlet update`](#updating-on-macos-and-windows).

What differs from a Linux host:

- `run`, `exec`, `ps`, `start`, `stop`, `rm`, NAT, the loopback forward of the SDKs, disk snapshots and `fork` work.
- Shared directories, memory snapshots, system disks, `build`, `commit`, bridges and a system host are not available. The host refuses them before it creates anything.
- NAT comes from `nestlet-net`, one process per machine. A machine reaches the internet and your local network, but no service that listens only on your computer's loopback.
- The host runs while you are signed in.
- When the host ends while machines run, they end with it, and the next start deletes them. Kept machines that were stopped stay.
- The [TypeScript SDK](../../sdks/typescript/README.md) works with `NESTLET_SOCKET` set to the pipe. The Go and Python SDKs and the embedded runtime are not supported on Windows.

### Updating

On Linux, `nestlet update` replaces `nestlet`, `nestletd` and the shell completion that `install.sh` wrote, then runs `nestlet daemon install` for each daemon on the machine that is behind. The release must carry the signature of Nestlet's release workflow; otherwise nothing changes. The system daemon needs sudo, and its step downloads and verifies the release again.

A running daemon restarts and its machines stop, so the command asks first. Kept machines can be started again; machines run with `--rm` are lost. A script passes `--yes`. If a daemon cannot be updated, the command exits nonzero and prints what to run; the new CLI works with the old daemon in the meantime. A `nestletd` started by hand has to be restarted by hand.

`nestlet update --channel dev` also offers development versions (`X.Y.Z-dev.N`), and `--channel stable` goes back to the newest stable one. The choice is kept in `$XDG_STATE_HOME/nestlet/channel`, or in `/var/lib/nestlet/channel` for root. Without `--channel` the command never installs a lower version. It also refuses a version whose daemon could not open the current state database.

On Linux only, `nestlet update --branch NAME` installs the newest build of a branch of the Nestlet repository, `main` included, without waiting for a release. Later updates follow that branch until `nestlet update --channel stable` returns to published versions. `nestlet --version` then ends in the commit, as in `0.7.0+1a2b3c4d`. On a machine without Nestlet, run `install.sh` first.

- GitHub gives these builds only to signed-in users: run `gh auth login`, or set `GH_TOKEN`. Installing a branch as the system daemon needs it too.
- The build must be signed for that branch and commit. Forks have no builds.
- GitHub deletes a build after 30 days. The installed programs keep working; `nestlet daemon install` for the system daemon downloads the build again and needs it.
- A branch that changes the guest files has no build, and the `branch-build` run says so.
- Two branches can use the same state database version for different contents. When a branch changes the database, the command asks first, even without a daemon. Use a test machine for those.

When the CLI is in a directory you cannot write, use `sudo` with its full path: `sudo /usr/local/bin/nestlet update`. As root it refuses a CLI that other users can change. Versions up to 0.7.0 have no `update`, and `update` refuses to return to them because they do not say which state database they use: run `install.sh`, then `nestlet daemon install`.

Versions 0.7.8 and earlier only trust releases signed before the repository moved to `tinfra-dev`, so their `nestlet update` refuses 0.7.10 and later. Run the installer once more, then `nestlet daemon install`; this restarts the host and stops its machines. From 0.7.9 on, `nestlet update` works directly.

#### Updating on macOS and Windows

`nestlet update` works for an installation made by `install.sh` on macOS or `install.ps1` on Windows. It installs only a release whose signature it verified, keeps the previous version on disk and runs `nestlet daemon install` if the host was set up. `--channel stable|dev` works as on Linux. `--branch` is Linux only: there are no branch builds for macOS or Windows.

The command asks before it stops running machines, and `--yes` accepts. A host that was stopped is stopped again after the update.

Version 0.7.4 and earlier do not have the command on these systems. Run the installer once more, then `nestlet daemon install`; this restarts the host and stops its machines. Versions after 0.7.4 can use `nestlet update`.

When upgrading an older installation, stop and disable `nestlet.socket` and `nestlet.service` explicitly in the affected system or user scope before installing the new units. Doing so can interrupt or destroy running machines. Installation refuses while the old units are active or enabled and does not stop them for you. The socket paths do not change.

One host for every user of a machine. `nestlet daemon install` (the default system scope; `nestlet daemon install --user` is the rootless install above) checks `/dev/kvm`, QEMU and OVMF, copies the verified `nestletd` to `/usr/local/libexec/nestlet/nestletd`, installs the guest assets under `/var/lib/nestlet/guest/<version>/` after checking each SHA-256, writes `nestletd.socket` and `nestletd.service` to `/etc/systemd/system/` and enables the socket. A rerun upgrades the binary, the assets and the units and restarts the service.

The service runs `nestletd --system`. A system host must run as root, ignores `XDG_*` and `HOME`, and reads its only optional configuration from `/etc/nestlet/host.json` (a regular file owned by root that no one else can write, or the host does not start). It keeps its state (store, cache, database) in `/var/lib/nestlet/` (mode 0700) and listens on `/run/nestlet/host.sock` (directory 0755, socket 0666); under socket activation `systemd` creates both. `--system` is explicit: `sudo nestletd` and a host started with `--managed` remain user hosts.

**What it enforces.** Every local user may connect; the host reads each connection's peer user id and serves nothing to a connection whose credentials it cannot read. Machines, snapshots and volumes belong to the user who created them: another user's resource is `NOT_FOUND`, the same answer as for one that does not exist, lists return only the caller's, and names (machines, volumes, snapshots, request IDs) are scoped per user. A disk a user sealed is that user's alone; disks the operator imported are everyone's. Root is not special for these. Detached machines that survive a host restart keep their owner. Images are one catalog that everyone lists, inspects and runs; a tag belongs to the user who loaded, built, committed or tagged it and only that user or root moves or removes it, tags a pull made are root's (a pull may move any tag), and removing an image's content by digest and `prune` are root's.

**What it does not.** Processes of one user are not told apart, a guest escape in anyone's machine reaches root (QEMU runs as root), disk ids are one namespace across users (a name another user sealed is `ALREADY_EXISTS`), and an image one user publishes is code another may run in a guest. The operator narrows who connects with a drop-in for the socket unit (`SocketMode=0660`, `SocketGroup=nestlet`). `max_machines_per_user` in `host.json` bounds one user; it is unset by default, so the host-wide `max_machines` applies to everyone together.

**NAT under AppArmor.** The distribution's AppArmor profile of `passt` allows it to create files only under `/tmp`, `$HOME` and libvirt's directories, so a system host keeps the socket and pid file of each passt in a private `/tmp/nestlet-passt-<pid>/` directory of root's instead of in the store.

**Unit hardening.** The service sets `ProtectHome=yes` and `NoNewPrivileges=yes`. A user host does not (it runs as the user).

**Directory volumes.** A system host uses isolated per-owner services to access directories, including those under `/home`, without removing `ProtectHome` from the host. A non-root user's volume is served with that user's identity, not root's. For a root caller, the daemon necessarily runs with root identity; it is confined to the shared directory with capabilities reduced and seccomp enabled. A daemon escape has greater impact in that case. QEMU itself still runs as root for every system-host machine.

### Native CLI smoke

For the real host smoke, use the [control fixture](../../crates/nestlet-runtime/tests/fixtures/control/README.md), rebuild the static preparation helper as in the [OCI preparation smoke](#guest-oci-preparation) and build a matching static `nestlet-agent` using the control fixture build instructions.

The native CLI smoke needs `NESTLET_CONTROL_SMOKE_FIXTURE` (with the `qboot.rom` of the guest assets copied into it), `NESTLET_OCI_HELPER`, `NESTLET_FOREGROUND_AGENT` (the static agent) and `NESTLET_CLI_SMOKE_SHELL`, an absolute path to a trusted static BusyBox binary with the `sh`, `nslookup` and `wget` applets. The fixture makes them available through `/bin/sh` and `/bin/busybox` in the local OCI image. With those variables set, run:

```sh
cargo test --locked -p nestlet-runtime --test host_grpc \
  real_qemu_native_cli -- --ignored --nocapture
```

This runs the default shell in a local PTY, lists it from a second terminal and checks resize, Ctrl-C, exit, cancellation and restoration of terminal settings. It also checks OCI-default and explicit commands, empty inventory and an unreachable host. The same smoke exercises DNS and HTTP against controlled host endpoints with `--network`, confirms that no port is forwarded and checks that a subsequent run remains offline.

For a Debian smoke against the configured repositories, use `nestlet run --network debian /usr/bin/apt-get -o APT::Update::Error-Mode=any update`. An image and everything its machine writes share a 16 GiB sparse disk, which takes host space only as it fills. The small test fixture disk is not sized for Debian package management.

### The CLI on machines

`nestlet run`, `exec`, `stop`, `start`, `rm` and `ps` (alias `nestlet list`) use `nestlet.machines.v1.MachinesService` on the local socket. The host no longer serves the removed `nestlet.host.v1.WorkspacesService`.

- **Host discovery.** The CLI connects to `--host SOCKET` (a global option before the command), else `NESTLET_HOST`, else the system host's `/run/nestlet/host.sock` when it exists and is trusted (owned by root, in a directory only root can change), else `$XDG_RUNTIME_DIR/nestlet/host.sock`. A system socket that exists but is not trusted stops the command naming the reason; one nobody answers on is skipped. It reads no configuration file (`host.json` and `NESTLET_CONFIG` belong to the host) and never spawns a host; a socket-activated host starts when the CLI connects, and the connect waits up to 30 s for it. Before connecting it checks that the socket directory is `0700` and the socket `0600`, both owned by the user, and refuses otherwise naming the paths. When nothing answers it exits nonzero with `no host answers at <socket>: run `nestlet daemon install` ... or start `nestletd` in a terminal`. A socket-activated host has no terminal, so when it exits with an error it writes the cause to `host.error` next to its socket (mode `0600`, at most 4 KiB) and to stderr (the journal); a later start that reaches serving removes the file. Any failing CLI command adds `the host's last start failed: <cause>` while that file exists, is a regular file of the user and fits the bound.
- Bare `nestlet run` (also `nestlet run --network`) is `nestlet run -it alpine /bin/sh`; the image and shell are constants of the CLI.
- `nestlet daemon install [--user] [--assets DIR] [--no-units] [--linger]` installs the system host (as root) or, with `--user`, the guest assets and the user units (see Socket activation and setup above and [System host](#system-host)). `--linger` needs `--user`.

- `nestlet run [-i|-t|-it] [--rm] [--name NAME] [--network] IMAGE [COMMAND...]` creates a machine from the catalog image reference `IMAGE` (`alpine`, `user/app:1`, a digest; the host pulls it first when the catalog lacks it, under its registry policy) with `CreateMachine` (`OWNERSHIP_MODE_DETACHED`, offline unless `--network`, `name` when `--name` is given) and runs the command (the image's default one, asked of the host with `ProcessStart.image_default`, when none is given) with `RunMachineProcess` (stdin, EOF, PTY size and resize). A detached machine has no owner: the CLI opens no `OwnMachine` stream and never calls `DeleteMachine`, so the machine keeps running when the command ends, fails, or the CLI gets Ctrl-C, `SIGTERM` or `SIGHUP` (those only stop the CLI and cancel the process). When a machine exists at the end, the CLI prints to stderr `machine <id> keeps running: nestlet exec -it <id> /bin/sh to enter, nestlet rm -f <id> to remove` (always the ID, never the name). The exit code is the process's code, or 128 plus its signal.
- `--rm` is the former behavior: `OWNERSHIP_MODE_STREAM`, kept alive with `OwnMachine`, and `DeleteMachine` on exit, error, Ctrl-C or `SIGTERM`/`SIGHUP`.
- `nestlet exec [-i|-t|-it] MACHINE COMMAND [ARG...]` runs a command in an existing machine with `RunMachineProcess`, with the same attachment, terminal and signal handling as `run`; the command is required. It never stops or deletes the machine. When the command exits but its output does not end within one second, `run` and `exec` fail with exit code 1 and say that the output may be incomplete. This happens when a process it started in the background keeps the output open. Time in which the client is not reading the output of the command does not count. A client that does not read, or a process that does not read its input, does not hold up the operations of other clients in the machine; calls that share a connection with unread output can wait for it. For input this needs a guest agent newer than 0.7.14: a machine with a system disk keeps its older agent until you update it, and there two such processes can still block the others. At most 64 processes can be attached to one machine at once, counting those that ended with output still unread; the next one is refused. Redirect the output of that process to get the exit code of the command: `sh -c 'server >/tmp/server.log 2>&1 &'`.
- `nestlet cp [--exclude NAME]... SOURCE DEST` copies a file or a directory between this computer and a running machine. Exactly one side is `MACHINE:PATH` with an absolute `PATH`; on Windows a drive letter is a local path. It is a tar stream over `RunMachineProcess`, so the image needs `sh` and `tar`, and there is no size limit. An existing destination directory receives the source under its name; otherwise the copy takes the destination name and missing parents are created. A source of `.` or ending in `/.` copies the contents of the directory. `--exclude` skips every file or directory of that name. File modes are kept where the receiving system has them, symbolic links are copied as links, device and FIFO entries are skipped with a warning, and ownership is not copied. A failed copy exits nonzero and may leave part of the files. The CLI refuses an archive from the machine that would write outside the local destination. Real host test: `cargo test -p nestlet-runtime --test host_grpc real_qemu::cli::real_qemu_copy_cli -- --ignored --exact`, with the same variables as the [native CLI smoke](#native-cli-smoke).
- `nestlet stop MACHINE` (`StopMachine`), `nestlet start MACHINE` (`RestartMachine`; the host refuses unless the machine is stopped and its message is shown) and `nestlet rm [-f] MACHINE` (`DeleteMachine`; without `-f` it refuses a RUNNING machine with `machine <id> is running: stop it first or use rm -f`) print the machine ID on success.
- `MACHINE` is an ID or a name. The CLI lists machines (following `next_page_token`) and takes the exact `machine_id` first; otherwise the exact name among machines that are not DESTROYED. No match, or more than one, is an error naming the reference, and nothing is touched.
- A machine started with `nestlet run` (not `--rm`) survives a host restart (`systemctl --user restart nestletd.service`, a reboot): the host powers its guest off and keeps its disks, the next host lists it as `stopped`, and `nestlet start` boots it again with its files (processes and memory are not kept). It is never started by itself. A host that crashes loses a machine that was running and keeps one that was stopped. Machines that are not detached (`--rm`, SDK stream and lease machines), those with a volume or a bridge, and those made by `nestlet fork` or `nestlet run --snapshot` are deleted when the host stops, even if they were stopped before; `nestlet snapshot` keeps their disk under a name. `nestlet rm` frees a kept machine's disk space; nothing expires them.
- `--network` asks for the `nat` network (user-mode NIC served by passt, no forward). When `CreateMachine` fails with `INVALID_ARGUMENT` or `FAILED_PRECONDITION`, the CLI prints the host's message, as it does for `RunMachineProcess`; other failures print `network-enabled machine failed to start`.
- `nestlet ps` lists machines with `ListMachines`, following `next_page_token`. Columns are `MACHINE ID`, `NAME` (empty when the machine has none), `IMAGE` (the reference the machine was started from, such as `alpine:3.20`; a machine without one shows the short image digest, `sha256:` and 12 hex digits) and `STATE` (`running`, `stopped`, `cleanup_failed`, or `unknown`). Destroyed machines are omitted. `ps` therefore also shows machines created by other clients of the host, not only CLI runs.
- `--network` is refused unless the host allows NAT and has passt: `nat network is forbidden by this host: remove "nat": false from host.json` or `nat network needs passt, which this host does not have: install the passt package`. NAT needs no setup otherwise and no service restart.
- With `foreground_guest_statistics` enabled, the command of an image machine runs in an isolated guest PID namespace (the shell is PID 2 and PID 1's root is not visible). A guest agent without `guest_statistics` refuses the run.
- The guest agent must have the `machine_process` capability.

Operator steps:

1. Upgrade the host first, then the CLI. Check that `NegotiateCapabilities` reports `machine_process` (and `nat_network` if anyone uses `--network`).
2. Run `nestlet run --rm IMAGE /bin/true` and `nestlet ps`; the machine must not remain listed after the command ends. Without `--rm` it stays listed as `running` until `nestlet rm -f`.
3. Update scripts that parse `ps` (`NAME` is a new second column, and a bare `run` no longer deletes its machine; add `--rm` to keep the old behavior).

Rollback: reinstall the previous host binary and `nestlet` binary together (and `nestlet@0.2.0` for TypeScript callers). There is no switch or compatibility mode. A machine left behind by a CLI killed with `SIGKILL` is reclaimed by the host after its ownership grace expires.

## Host fault injection (test builds only)

Cleanup states that a real QEMU and a real guest agent do not produce on demand (a VM that ignores its termination, a process stop the guest does not confirm, a failing or stalled cleanup step) are reached with a separate host binary, built with the `fault-injection` Cargo feature of `nestlet-runtime`. It is for tests only: the feature is off by default, no other feature enables it, and it is never part of a release build.

```sh
cargo build -p nestlet-runtime --features fault-injection --bin nestletd
NESTLET_FAULT_HOST_BIN=$PWD/target/debug/nestletd   # for the SDK conformance runners
cargo test -p nestlet-runtime --features fault-injection --test host_grpc real_qemu_fault -- --ignored
```

The binary behaves as the normal host unless the host configuration has a `faults` section; with one it prints a warning to stderr at start. A host built without the feature refuses a configuration that has `faults` (`fault injection is not compiled into this host`) and exits before it binds its socket, so a configuration written for the fault host cannot silently run against a normal one. Clients cannot enable, see or select faults: no request field, metadata or capability changes.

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
and publishes nothing. File times are not kept, so PAX `mtime`, `atime` and `ctime`
are ignored. File capabilities of regular files (`SCHILY.xattr.security.capability`,
revision 2 or 3) are kept unchanged, the revision 3 root id included, or preparation
fails. Other PAX attributes, including size,
ownership and other xattrs, global PAX, mixed GNU/PAX metadata, sparse records,
absolute member names or hardlink sources, special files outside `dev`, other tar extensions,
setuid directories and sticky bits on non-directories are rejected. Device nodes and
FIFOs under `dev` are skipped: the guest mounts its own `/dev`. A descriptor's embedded
`data` is ignored, because the blob itself is read and verified.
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
`nosuid` also disables file capabilities: a program on this disk keeps the attribute
but does not get the capability when it runs. Containers that a container engine
starts inside the machine are not affected.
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
command gets a private mount namespace with its own `/dev` and `/proc`. `/dev` is read-only and
holds `null`, `zero`, `full`, `random`, `urandom`, `tty`, the `fd`, `stdin`, `stdout`, `stderr` and
`ptmx` links, a new `pts` instance, and a `shm` tmpfs of half the machine's memory. It has no block
device. `/dev/shm` belongs to one command: two `exec` in one machine do not share it. `/proc` is
read-only with `nosuid,nodev,noexec,hidepid=2` and shows process entries and the guest-wide ones,
such as `/proc/meminfo` and `/proc/cpuinfo`. None of this is a boundary inside the machine: it is
not a PID namespace, so other guest processes are visible to the same user or a privileged command,
and image root can mount more. The boundary is the virtual machine. The controlled guest needs `/sys`
for temporary staging, procfs with these options, tmpfs, and permission to
configure loopback, create namespaces and create device nodes.
Missing mountpoint directories are created on the private overlay; symlinks
and non-directories prevent startup. Mounts hide any underlying entries until
the namespace disappears and are not exported with the disk. Empty mountpoint
directories may remain. Boot-guest commands do not receive these mounts.

An x86-64 image machine can run Docker Engine if its image has it; Nestlet does not install or start it.
In the command that starts `dockerd`, image root first mounts what Docker needs and the default view lacks:

```sh
mount -t proc proc /proc
mount -t sysfs sysfs /sys
mount -t cgroup2 cgroup2 /sys/fs/cgroup
```

Those mounts belong to that command. Another `exec` that needs them joins it with
`nsenter -t "$(pidof dockerd)" -m`. Published ports are reachable inside the machine. This was tested on
Linux x86-64 with Docker 29.10.2; the aarch64 guest kernel lacks these options.

When `foreground_guest_statistics` is enabled, an image machine's command requires a guest agent
that advertises support for this view. It runs in its own PID namespace with reduced capabilities,
so it cannot access the guest agent's processes or remount procfs. This mode is intended for trusted
images and requires guest PID namespaces and `close_range`. It does not change networking or make
changes to an image persist after exit. The SDKs' one-shot `exec` does not use it.

For a workspace disk with networking enabled, `enable_control` prepares DNS
once, before allowing any Nestlet processes: if `/etc/resolv.conf` is absent,
it creates a fallback pointing to the `10.0.2.3` forwarder of the NAT network. Existing files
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
to attach user-mode networking (a passt process of the machine, joined by a virtio NIC; needs `passt` on `PATH`). `forwards` may be empty.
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

The guest must configure the NIC, address, route and resolver itself, or ask
passt's DHCP. The controlled network fixture uses `10.0.2.15/24`, gateway
`10.0.2.2` and resolver `10.0.2.3` (passt answers there with the host's resolvers;
a host whose only resolver is a loopback stub such as systemd-resolved's works too).
User-mode networking provides connectivity, not a firewall or enforced proxy:
the guest reaches the outside, including the host's own LAN addresses, but not the
host's loopback (`localhost`) services. IPv6 forwarding, wildcard host binds, automatic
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
`http: Some("http://192.0.2.7:3128".into())` (the host's own address, which passt
reaches; the gateway `10.0.2.2` and guest `127.0.0.1` do not refer to the host's
loopback). Configure host binding and access separately.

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
