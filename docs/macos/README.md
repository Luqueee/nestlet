# macOS guests on Virtualization.framework

**Status: experimental; run on one Mac, at the runtime's Rust API.** A macOS workspace starts with
`Workspace::start_macos` (see [Starting a guest](#starting-a-guest)); the host service
(`nestlet.machines.v1`), the CLI and the TypeScript client do not expose it, and a host configured with a
macOS guest refuses OCI preparation. Everything was run on one machine (see
[Evidence](#evidence)). Nothing here claims networking, saving or restoring state, a minimum macOS
version, performance, a security property or any licensing position; those are untested or out of
scope.

A macOS guest boots from a **bundle**: the installed disk, its auxiliary storage and its hardware
model, sealed by a manifest of SHA-256 digests. Each workspace instance gets its own copy-on-write
clone of the disk and auxiliary storage and its own machine identifier; the bundle is only read.
The guest runs the Darwin `nestlet-agent` as a LaunchDaemon, which connects out to the host over a
virtio socket (port 1024) and speaks guest control v3. It advertises no capability: it starts
guest-root processes and reports their output and exit status.

## Requirements

- An Apple silicon Mac. Building a bundle needs macOS 27 or later on the host (the first-boot
  account setup uses an API introduced there); the helper builds with `swift` (Xcode command line
  tools) and the agent with Rust 1.99.1 and `protoc` (`PROTOC`).
- A restore image (`.ipsw`) that you obtain from Apple yourself. Nestlet does not download,
  provide or redistribute one and accepts no terms for you.
- Disk: a bundle is a sparse 64 GiB raw disk (about 25 GiB used after install) plus the image.

## Build a bundle

From the repository root, on the Mac:

```sh
bash helpers/vz/build.sh                                  # builds and signs nestlet-vz-helper
cargo build --release -p nestlet-agent                    # the Darwin agent
printf '%s\n' 'choose-a-password' > /path/to/password && chmod 600 /path/to/password
repo=$PWD
(cd scripts && bun run macos:install-agent && bun run macos:build \
  --restore-image /path/to/UniversalMac.ipsw \
  --agent "$repo/target/release/nestlet-agent" \
  --output /path/to/bundle \
  --user builder --password-file /path/to/password)
```

Bun 1.4.2 is needed on the Mac; the guest needs none (the installer is compiled into an executable).

The script does four things, each of which you can also run by hand:

| Step | Tool | Input you supply | Check |
| --- | --- | --- | --- |
| Install | `nestlet-vz-helper install --restore-image F --output DIR` | the restore image | prints `installed macOS <build> into DIR`; DIR holds `disk.img`, `auxiliary.bin`, `hardware-model.bin` |
| First boot | `nestlet-vz-helper provision --bundle DIR --user U --password-file P` | account name and a password file | prints the guest's MAC; a DHCP lease and SSH for `U` appear; it needs a graphics device (no window) and a NAT network, only for this step |
| Agent | `scp` and `ssh` with the `install-agent` executable and `dev.nestlet.agent.plist` | the agent binary | the digest `install-agent` prints equals the binary's SHA-256 |
| Seal | `bun run macos:seal DIR --guest-build B --agent-sha256 H`, after `shutdown -h now` in the guest | none | `cargo run -p nestlet-vmm --example verify-bundle -- DIR` prints the bundle digest |

On any failure the script removes the output directory. The password is read from the file, never
passed as an argument; SSH to the build guest uses a throwaway host key on the private NAT of that
guest. The account, its password and Remote Login stay in the bundle's disk, so treat the bundle
and the password file as sensitive. On a macOS host before 27, or with a helper built with a Swift
before 6.4 (the one in the macOS release archive), `provision` refuses to run: complete
Setup Assistant by hand instead (a window is needed; not automated or recorded here), then continue
from the agent step.

A sealed bundle is a directory with exactly `disk.img`, `auxiliary.bin`, `hardware-model.bin` and
`manifest.json` (`{"version":1,"files":{…},"guest_build":…,"agent_sha256":…}`). The runtime
verifies the manifest and the three digests before every start (one pass over the disk) and
rejects a missing, extra, modified or non-regular file.

## Starting a guest

```rust
let backend = Arc::new(VzBackend::macos(helper, bundle));
let mut workspace = Workspace::start_macos(MacOsWorkspaceConfig {
    backend,
    resources: MachineResources { cpus: 4, memory_mib: 8192 },
    startup_timeout: Duration::from_secs(180),
    shutdown_timeout: Duration::from_secs(15),
})?;
workspace.enable_control(Duration::from_secs(60))?;
// workspace.spawn(...) runs guest-root processes; workspace.stop() removes the instance.
```

`start_macos` verifies the bundle first (a failed check creates nothing), clones the disk and
auxiliary storage into a private instance directory, starts the helper and waits for the agent's
readiness message. There is no kernel, base image, network, proxy, workspace disk or OCI image in
the configuration; the older `Workspace::start*` functions refuse a macOS platform and name what
is missing. Commands run in the guest root only: a workspace-root request, foreground attach and
DNS setup are refused before they reach the guest. The guest has 4 CPUs and 8 GiB in the recorded
runs; the framework refuses smaller values with its own reason.

## Host configuration

```json
"backend": { "kind": "vz", "helper": "/absolute/helper", "guest": "macos", "bundle": "/absolute/bundle" }
```

or `BackendConfig::Vz { helper, guest: VzGuest::MacOs { bundle } }` in Rust. `guest` defaults to
`linux`; a bundle is only valid with `macos`. The helper's flags, exit statuses and the `install`
and `provision` commands are in [`helpers/vz/README.md`](../../helpers/vz/README.md).

## Limits observed

- The framework refuses to start a third macOS guest while two run, with `VZErrorDomain` Code=6,
  "The maximum supported number of active virtual machines has been reached." The helper then
  exits 1 and the first two are unaffected. Nothing here works around or promises that limit.
- The control stream is one session per boot: the helper bridges the first guest connection and
  refuses a second, so the agent has no KeepAlive.

## Cost of verification

The runtime hashes the whole disk file before every start. On the recorded Mac a 64 GiB sparse
disk (25 GiB used) took 120 s in a release build (the same check in a debug build did not finish in
5 minutes). Size the disk with `--disk-gib` accordingly; a cached verification record is not
implemented.

## Evidence

One host: Apple M5, macOS 27.2.1, Swift 6.4.2, Rust 1.99.1. One guest: macOS 27.2.1, build 26B131
(restore image `UniversalMac_27.2.1_26B131_Restore.ipsw`, SHA-1
`834e8fd6d68520b2cabf0dc66cea28c2fc1462df`). Every row is one run by hand unless stated, on
2026-12-13.

| What was run | Result |
| --- | --- |
| `install` from the restore image | a bundle that booted; about 4.5 minutes; 25 GiB used of a 64 GiB sparse disk |
| First-boot account setup (framework start options) | SSH for the account about 100 s after start with a graphics device and no window; SSH stayed refused for 12+ minutes in a first boot without one (one run each) |
| Boot of the provisioned disk with no graphics device and no window | LaunchDaemon connected over vsock 10-15 s after start; nobody logged in |
| Guest-initiated virtio socket to the host listener | bytes both ways; a connect with no listener fails at once and the client retries |
| A disk first booted under one machine identifier, booted under a fresh one | booted; the identifier file was written with mode 0600 |
| Clones (`clonefile`) of the bundle disk, three instances | three distinct identifiers; third start refused (above) |
| `nestlet-vz-helper --boot macos` with a stand-in control socket | bytes reached it, its reply reached the guest, `shutdown` ended the VM and the helper exited 0; a missing socket exits 1 naming it; killing the helper left no VM |
| Darwin agent as LaunchDaemon, driven by a throwaway host-side driver | READY 11.4 s after the helper started; negotiated `macos`/`arm64` with no capabilities; `uname -sm` = `Darwin arm64`; exit code and stderr reported; workspace root refused; `Stop` confirmed |
| `cargo test -p nestlet-vmm`, `-p nestlet-agent` on the Mac | pass (29 and 12 tests) |
| `build-bundle.sh` (now `bun run macos:build`) from scratch following this document (user `builder`, password file, the helper and the release agent built on the Mac) | ran unattended to a sealed bundle in about 9 minutes (install, first boot with SSH, agent install, shutdown, seal) with no manual step; the installed agent digest matched the binary; a fresh instance of it reached `NESTLET_READY_V1` 6.9 s after the helper connected to a stand-in control socket |
| `Workspace::start_macos` through the shared conformance suite (`NESTLET_TEST_BACKEND=vz`, `NESTLET_VZ_MACOS_BUNDLE`, release build; bundle digest `a67f35b7…0ed5`, agent `9b4527b6…520d`) | `guest_conformance` passed in 786 s, five bundle verifications included. The three `macos_*` cases passed: ready and owned cleanup with the bundle's files unchanged; `uname -sm` = `Darwin arm64`, uid 0, an exit code with its stdout and stderr, env and cwd, a workspace-root command refused before it reached the guest, `Stop` of `sleep 120` confirmed (SIGTERM); two concurrent instances with separate disks and different `IOPlatformUUID`, a third start refused with the framework's reason, no directory left and the first two still running, then both stopped. The other eleven cases were skipped, each naming a missing capability (`LinuxGuest`, `WorkspaceDisk`, `UserNetwork`) |
| `verify-bundle` (release build) on that 64 GiB sealed bundle | passed, 120 s: the manifest check reads every byte of the disk, so each start pays this unless the disk is smaller (`--disk-gib`) |

**Untested:** any other host or guest macOS version, other Macs, Intel Macs, a host login session
requirement (the Mac had a user session throughout), FileVault, a second guest connection to the
helper, the agent killed while running, performance and timings beyond those above, networking,
saving or restoring state, a Linux or other host building the bundle, and any workspace started
through the host service, the CLI or the TypeScript client (not exposed).
