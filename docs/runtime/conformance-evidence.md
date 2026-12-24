# Conformance evidence

Which test proves each capability that `MachinesService.NegotiateCapabilities` advertises (`api/nestlet/machines/v1/machines.proto`). The tables map capabilities to tests and record no results: nothing in them was run when they were written. What actually ran is in [Recorded run](#recorded-run-2026-12-15) and [Python SDK](#recorded-run-of-the-python-sdk-2026-12-23) below, in the evidence tables of [the runtime guide](README.md) and in [macOS guests](../macos/README.md).

Levels:

- **Unit**: the SDK against a fake gRPC host (`sdks/typescript/test/unit`), or the Rust host against a scripted or fake backend (`crates/nestlet-runtime/tests/unit`). No VM boots.
- **Real guest**: a real `nestlet-host` boots QEMU/KVM guests. Rust: `#[ignore]` tests; TypeScript: `sdks/typescript/test/real`, run with `npm run test:real` through Tinfra (`sdks/typescript/tinfra.config.ts`), which needs `NESTLET_HOST_BIN`, `NESTLET_KERNEL`, `NESTLET_INITRAMFS`, `NESTLET_BOOT_IMAGE`, `NESTLET_BLANK_DISK`, `NESTLET_CACHE_DIR`, `NESTLET_SYSTEM_DISK_STORE`, `NESTLET_SYSTEM_DISK_ID`, `NESTLET_OVMF_CODE` and `NESTLET_OVMF_VARS`.

- **Conformance scenario**: a language-neutral scenario of `api/conformance/scenarios` that names the OpenSpec scenario it verifies and runs with every SDK against a fake host (the real `nestlet-host` with placeholder assets and a QEMU stand-in: no VM) or a real one (the lab of the real-guest tests). The TypeScript runner is `npm run conformance:fake` (part of `npm run verify`) and `npm run conformance:real`; each run reports passed, failed or skipped per scenario and the host kind. What the format cannot express is listed in `api/conformance/README.md` ("Not expressible as data").

Every row's host assumption includes QEMU with KVM on Linux x86-64 and a host started with `host.system` (the machine API is QEMU-only). Guest: the Linux system disk (`crates/nestlet-runtime/tests/fixtures/system-disk`) unless the row says otherwise.

## Machine capabilities

| Capability (`NegotiateCapabilities` field)         | Needs besides the above                                                                                                  | Real-guest proof                                                                                                                                                                                                                                              | Unit proof                                                                                                                                                           | Unsupported combinations (host wording)                                                                                                                          |
| -------------------------------------- | ------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `system_disks`: start, exec, seal      | OVMF code and vars template; a sealed system disk store                                                                  | `sdks/typescript/test/real/system-disk.test.mjs` ("starts, runs a command, seals and destroys a machine"); `crates/nestlet-runtime/tests/system_disk.rs` (`#[ignore]`, needs `NESTLET_SYSTEM_DISK`)                                                           | `crates/nestlet-runtime/tests/unit/system_disks.rs`, `host_grpc_machines.rs`; `sdks/typescript/test/unit/machines/*`                                                 | a machine that was forked from, or is a fork, cannot be sealed                                                                                                   |
| exec and files (`files`)               | guest agent in the disk or image                                                                                         | `real/commands.test.mjs` (argv, status, streams, bounds; file round trip and root escapes; image-machine files)                                                                                                                                               | `sdks/typescript/test/unit/machines/files.test.mjs`                                                                                                                  | none stated                                                                                                                                                      |
| restart                                | none                                                                                                                     | `real/restart.test.mjs`, `real/lifecycle.test.mjs`                                                                                                                                                                                                            | `host_grpc_machines.rs` (`a_restart_applies_the_same_network_again_and_cleans_up_when_it_does_not_come_up`); `unit/machines/restart.test.mjs`                        | "a machine that had a volume cannot restart"; a guest that cannot restart is refused                                                                             |
| `bridge_network`, `bridges`            | an approved bridge in `bridges` of the host configuration (the host attaches a TAP to it); a DHCP service on the bridge for DHCP plans | `crates/nestlet-runtime/tests/fixtures/system-disk/lan-lab.sh` and `lan-lab.mjs`: a manual script that must run in a disposable network namespace (DHCP, lease change, timeout, static, duplicate address, inbound, restart). Not part of `npm run test:real` | `host_grpc_machines.rs`; `sdks/typescript/test/unit/machines/network.test.mjs`, `observed-network.test.mjs`                                                          | a machine attached to a bridge cannot be forked; cannot be snapshotted ("bridge networking is unsupported"); image machines do not support bridge networking |
| `nat_network`                          | host offers user-mode NAT                                                                                                | none found                                                                                                                                                                                                                                                    | `host_grpc_machines.rs` (`nat_is_refused_when_the_host_does_not_offer_it_and_never_replaces_a_bridge`, `nat_connections_are_never_carried_into_a_restore_or_a_fork`) | a machine with NAT networking cannot be snapshotted; a restore has no network; a fork takes a network only when asked                                            |
| `live_disk_capture`: fork | none | `real/system-disk.test.mjs` covers disk forks without directory volumes. | `unit/machines/*`, `host_grpc_machines.rs` | A machine attached to a bridge cannot be forked; directory-volume sharing and copying require separate real-guest verification. |
| `disk_snapshots`: snapshot, start from it, list, remove | QEMU, on Linux | `checkpoints.disk-snapshot-*` on a real host and embedded | `unit/disk_snapshots.rs`, `host_grpc_machines.rs`, `unit/machines/disk-snapshots.test.mjs` | Not offered on macOS. |
| `memory_checkpoint`: snapshot, restore | a guest agent that can resume a control session after restore | `real/checkpoints.test.mjs` covers memory restore without directory volumes. | `unit/machines/snapshots.test.mjs`, `host_grpc_machines.rs` | Bridge and NAT machines cannot be snapshotted. Directory-volume sharing and copying require separate real-guest verification. |
| `volumes` | host directory-volume support and virtiofsd | `real/volumes.test.mjs` covers shared mounts, guest ownership, read-only access, copied forks, repeated restores and image mounts. | `crates/nestlet-runtime/tests/unit/volumes.rs`; `unit/machines/volumes.test.mjs` | A guest process accessing a mount can block if its virtiofsd exits. |
| `images`, `max_archive_bytes` | an empty image catalog for the host | `real/images.test.mjs`, `real/image-start.test.mjs`, `real/volumes.test.mjs` | `crates/nestlet-runtime/tests/unit/images.rs`, `oci_cache.rs`; `unit/machines/images.test.mjs`, `image-start.test.mjs` | none stated |
| `image_pull`, `registries`             | network access from the host to a permitted registry                                                                     | `real/pull.test.mjs` (a permitted registry; a public Docker Hub image)                                                                                                                                                                                        | `crates/nestlet-runtime/tests/registry_pull.rs`; `unit/machines/pull.test.mjs`                                                                                       | registries outside `registries` are refused                                                                                                                      |
| `build`, `build_networks`              | the build VM                                                                                                             | `real/build.test.mjs`                                                                                                                                                                                                                                         | `crates/nestlet-runtime/tests/unit/build_stage.rs`, `dockerfile.rs`; `unit/machines/build*.test.mjs`                                                                 | a build asks only for networks listed in `build_networks`                                                                                                        |
| `commit`                               | the build VM                                                                                                             | `real/commit.test.mjs`; conformance `images.commit-keeps-machine-running`, `images.commit-refused`, `images.commit-system-disk-machine-refused`, `builds.build-commit-reuse` (Go and TypeScript, real host)                                                                                                                                                                                                                                        | `unit/machines/commit.test.mjs`                                                                                                                                      | none stated                                                                                                                                                      |
| `machine_lease_ms`                     | none                                                                                                                     | `real/restart.test.mjs` ("a machine whose owner goes silent is reclaimed by the host, stopped or not"), `real/owner-reclaim.test.mjs`; conformance `machines.abandon-is-reclaimed` (Go and TypeScript, real host)                                                                                                                                                        | `unit/machines/owner.test.mjs`                                                                                                                                       | none stated                                                                                                                                                      |

Contract handling in the SDK (a peer that serves another service version, or advertises a capability it does not implement, is `UnsupportedHostError`) is unit-level only: `sdks/typescript/test/unit/host-contract.test.mjs`. `Negotiate` carries no version number.

## Workspace conformance (runtime library)

`crates/nestlet-runtime/tests/conformance.rs` and `conformance/*.rs` run one case list against a selected backend. Each case declares the capabilities it needs and is reported as skipped when the backend or fixtures lack one. These are workspace cases, not machine cases.

| Case                                                                                                               | Level                               | Needs                                                                                     |
| ------------------------------------------------------------------------------------------------------------------ | ----------------------------------- | ----------------------------------------------------------------------------------------- |
| `lifecycle_conformance`                                                                                            | unit (scripted backend, no VM)      | nothing                                                                                   |
| `guest_ready_and_owned_cleanup`, `legacy_guest_control_rejected`                                                   | real guest, `#[ignore]`             | real backend and the readiness or pre-v3 control fixture                                  |
| `guest_control`, `guest_process_execution`                                                                         | real guest, `#[ignore]`             | guest control, Linux guest                                                                |
| `workspace_exec`, `workspace_disk`                                                                                 | real guest, `#[ignore]`             | guest control, workspace disk                                                             |
| `workspace_network_offline`, `forwarding_collision_and_isolation`                                                  | real guest, `#[ignore]`             | user network with host forwards                                                           |
| `workspace_default_dns`, `local_dns_http_https_and_proxy`, `default_dns_forwarder`                                 | real guest, `#[ignore]`             | user network                                                                              |
| `guest_oci_preparation`, `consumer_api`                                                                            | real guest, `#[ignore]`             | Linux OCI fixture (the former also user network and host forwards)                        |
| `macos_guest_ready_and_owned_cleanup`, `macos_guest_control_and_processes`, `macos_concurrent_instances_and_limit` | real guest, `#[ignore]`, macOS only | a sealed macOS bundle (`NESTLET_VZ_MACOS_BUNDLE`) on macOS aarch64 with the signed helper |

## Not covered

- The VZ backend declares no user network, so the network, forwarding and `guest_oci_preparation` cases are skipped there; it has no state save or restore (runtime guide).
- The macOS guest is a separate, experimental workspace mode (see [macOS guests](../macos/README.md)). The machine API (`host.system`) is QEMU-only, so none of the machine rows above applies to it.
- `lan-lab` is a manual script, so bridge networking has no proof in `npm run test:real`. NAT of an image machine has real-guest proof through `real_qemu_native_cli` (`nestlet run --network`); NAT of a system disk has none.
- Combinations the host refuses are listed in the table in the host's own words; a refusal is proven only where a test in that row exercises it.

## Conformance scenarios

Where the scenarios of `api/conformance/scenarios` cover a capability, by host kind. Fake scenarios need no guest; real ones need the lab environment above (`NESTLET_OCI_ARCHIVE` for the image-machine scenario, `NESTLET_BUILD_DISK_ID` for builds). A scenario whose host lacks a capability it `requires` is reported as skipped with that capability named (the fake host reports no `build`, `commit` or `image_pull`).

| Area (suite)                    | Fake host                                                                                                              | Real host                                                                                                                                                        |
| ------------------------------- | ---------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `volumes`                       | create, duplicate, size above policy, open, open missing, remove and recreate, relative and overlapping mount paths    | exclusive ownership, removal while mounted, reuse after stop, persistence after destroy, snapshot and fork refused, the `volume_in_use` reason                   |
| `images`                        | save and load round trip, damaged and unsafe archives refused, moved tag, prune, pinned reference                     | pull from an unpermitted registry, removal of an image a machine uses                                                                                            |
| `network`                       | unapproved bridge, missing default bridge, invalid static address; invalid start plans (`machines`)                    | none (needs a bridge in `bridges` of the host configuration)                                                                                                                   |
| `machines`, `commands`, `files` | none (no guest)                                                                                                        | literal argv and status, output bound, timeout, file round trip, escaping links, restart, reused name, seal                                                      |
| `checkpoints`                   | none                                                                                                                   | restore twice, duplicate snapshot name, removal with live restores, fork without runtime state; disk snapshots of image and system machines, across a host restart, wrong kind, fork of an image machine                                                                   |
| `builds`                        | skipped: no `build`                                                                                                    | failing step, copy behind an escaping link, unsupported Dockerfile instruction                                                                                   |

Real-host scenarios have not run in CI; a claim of conformance names the host kind its report states.

## Recorded run (2026-12-15)

One run of the conformance scenarios of `api/conformance/scenarios` through the Go and TypeScript SDKs against a real `nestlet-host`, on commit `3ad58bf` of `main`. It is a record of one lab machine on one day, not a claim about other hosts.

**Host.** AMD Ryzen 7 9700X, Linux 7.3.8 (CachyOS), `/dev/kvm` accessible, QEMU and `qemu-img` 11.1.4, OVMF (`edk2` 4M code and vars), Rust 1.100.1, Go 1.26.0, Node 25.9.0. `nestlet-host` built in the dev profile.

**Guest.** The sealed Linux system disk `a1` of the lab store (role `node`, 1,019,019,264 bytes, sha256 `1e01bad2…db32`), a Debian 13 disk with the systemd-managed guest agent (`crates/nestlet-runtime/tests/fixtures/system-disk`), kernel 6.12.63 built from the fixture. Image machines use the OCI archive fixture (`NESTLET_OCI_ARCHIVE`) and, for pull, commit and build scenarios, `docker.io/library/busybox:1.37` pulled from Docker Hub: those scenarios needed network access from the host. Builds used the sealed build disk `b2`.

**Dependencies.** Real-run variables as listed in `api/conformance/README.md` and the SDK READMEs (`XDG_DATA_HOME` as the install-shaped guest directory, which replaced the four `NESTLET_KERNEL`, `NESTLET_INITRAMFS`, `NESTLET_BOOT_IMAGE` and `NESTLET_BLANK_DISK` variables the recorded run used, `NESTLET_CACHE_DIR`, `NESTLET_SYSTEM_DISK_STORE`, `NESTLET_SYSTEM_DISK_ID`, `NESTLET_BUILD_DISK_ID`, `NESTLET_OVMF_CODE`, `NESTLET_OVMF_VARS`, `NESTLET_OCI_ARCHIVE`). Generation and API checks pin `protoc` 36.2, `buf` 1.76.0 and `api-linter` 2.4.1 (`scripts/ci/tools.ts`).

**How it ran.** TypeScript: `node test/conformance/run.mjs --host real`. Go: `go run ./conformance --host real`. Both at once, each in its own sandbox (the shell script of the time, now `nestlet-rig sandbox`: user, PID and mount namespaces, an overlay of the lab store, an empty image catalog, its own build directory, cache and temporary directory), so neither saw the other's QEMU processes or state. The lab store itself was not modified.

| Area | TypeScript | Go |
| --- | --- | --- |
| `volumes` | 14 passed | 14 passed |
| `images` | 14 passed | 14 passed |
| `builds` | 4 passed | 4 passed |
| `machines` | 4 passed | 4 passed |
| `checkpoints` | 3 passed | 3 passed |
| `commands` | 3 passed | 3 passed |
| `files` | 2 passed | 2 passed |
| `errors`, `forks`, `lifecycle`, `references`, `system-disks` | 1 passed each | 1 passed each |
| `network` | 3 skipped | 3 skipped |
| **Total** | **49 passed, 0 failed, 3 skipped** | **49 passed, 0 failed, 3 skipped** |

Wall time 555 s (TypeScript) and 503 s (Go), both running at once on one machine, with another job running beside them. The two skip reasons were `network.unapproved-bridge` (the host reports no `bridge_network`: no bridge was configured in `bridges` of the host configuration) and `network.missing-default-bridge` and `network.invalid-static-address` (scenarios that run on fake hosts only). No QEMU process was left after the run.

**Not covered by this run, and why**
- `nat_network`: the lab has no user-mode NAT prerequisite, so there is no scenario and no proof. Unavailable prerequisite, not a pass.
- `bridge_network` on a real guest: no bridge was configured, so the three `network` scenarios skipped. Bridge networking has only the manual `lan-lab` script.
- Hosts other than QEMU/KVM on Linux x86-64 (the VZ backend, macOS guests) and guests other than the Debian 13 system disk and busybox: not run.
- A machine whose owner process is killed (as opposed to `abandon`): `real/owner-reclaim.test.mjs` in TypeScript only, last run before this record (machine destroyed after 3159 ms, QEMU gone after 3175 ms, advertised bound 6250 ms).
- The fake-host run is the CI job `client`/`go`; the real-guest runs are not part of CI.

**Combinations refused in that historical run** included image mounts and mounting the same image-backed volume twice. Those restrictions do not describe the current directory-volume design; the real-guest coverage above predates it.

## Recorded run of the Python SDK (2026-12-23)

The Python runner on both kinds of host, on the branch that added the SDK, compared with the Go and TypeScript runners on the same machine and the same guest and host builds. It is a record of one lab machine on one day.

**Machine.** AMD Ryzen 7 9700X, Linux 7.3.9 (CachyOS), QEMU 11.1.4, Python 3.12.12. The embedded runs use the published 0.7.0 engine; for Python, with `libnestlet_ffi.so` built from the branch.

| Host | Python | Go | TypeScript |
| --- | --- | --- | --- |
| Embedded engine, 108 scenarios | 78 passed, 0 failed, 30 skipped | 78 passed, 0 failed, 30 skipped | 78 passed, 0 failed, 30 skipped |
| External `nestletd` 0.7.0, the 102 scenarios `nestlet-rig` runs | 98 passed, 0 failed, 4 skipped | 98 passed, 0 failed, 4 skipped | 98 passed, 0 failed, 4 skipped |

Every scenario had the same status and the same cause of skip in the three SDKs.

**How it ran.** Go and TypeScript on the external host: `nestlet-rig run --sdk go,ts` on one node. Python: one `nestlet-rig sandbox -- python -m conformance --host real --id <id>` per scenario, on the guests that run had prepared. Embedded: `make conformance-engine`, `go run ./conformance --host engine` and `node test/conformance/run.ts --host embedded`, with an empty `PATH` and no daemon.

**Skips on the external host.** Two scenarios need a bridge, which was not configured. The two `forwarding` scenarios need `passt`, which is not in the `PATH` that the rig prepares; with `passt` added to it, both passed from Python.

## Recorded run of the macOS host (2026-12-24)

Runs by hand and with scripts on one laptop on one day, on the branch that added the [macOS host](README.md#macos-host). Its programs reported `0.7.3-dev.1`.

**Machine.** MacBook Pro, Apple M5, 24 GB of memory, macOS 27.2.1 (26B131), Swift 6.4.4. The host was the archive's layout installed with `nestlet daemon install` in the session of the laptop's own user.

| What | Result |
| --- | --- |
| `run --rm alpine`, exit status, interactive shell with its size and a resize, Ctrl-C | pass; the guest is `aarch64` and no machine is left |
| `--network`: DNS, HTTP, HTTPS and `apk add`; the router of the local network | pass |
| 1 GB from the laptop to a machine and back, and four such downloads at once | pass, SHA-256 equal; about 270 MB/s down and 250 MB/s up |
| `stop`, `start`, `exec` on a kept machine, also across `daemon stop`, `start` and `restart` | pass; the file written before is there |
| `daemon install` repeated, with an invalid `host.json`, and with a socket path of 107 bytes | pass; the last two exit nonzero with the host's reason |
| `kill -9` of `nestletd` with two running machines and a stopped one | no process of theirs left after 0.2 s; launchd started the host after 51 s, with only the stopped one |
| Refusals: volumes, snapshots, `update`, `--linger`, an image for `linux/amd64` only | pass, nothing left behind |
| From a guest: the host's loopback through the gateway, packets sent from the gateway's address, packets forged for `127.0.0.1` and `0.0.0.0`, and a flood | nothing reached the host; the flood ended only that machine's network |
| VZ conformance with `nestlet-net` | 16 passed, 0 failed; 8 of the 16 only report a capability this run lacks. The `legacy` case did not run: no fixture |
| TypeScript, Go and Python SDK over `NESTLET_SOCKET` or a socket path: start, exec, forward; and without a socket | pass; without one, the error names `nestlet daemon install` |
| A forwarded port | answers on `127.0.0.1` and is closed on the laptop's other address |
| The archive built by CI (macOS 15 SDK) installed with `install.sh` over nothing: `run`, `--network`, `stop`, `start`, `daemon restart` and `kill -9` of `nestletd` | pass; the first `run` took 5.5 s with the image download, the second 1.1 s |
| The release `v0.7.3-dev.1` installed with its `install.sh`: `daemon install`, `run`, `--network`, `ps`, `stop`, `start`, `exec`, `rm`, and a refused snapshot | pass; the first `run` took 5.1 s, the second 1 s |

`run --rm alpine true` took 1.1 to 1.5 s, and 1.4 to 1.5 s with `--network`. `stop` took 0.1 s and `start` 1 s. An idle host used 2 to 16 MiB of memory; each running machine added about 26 MB for `nestlet-vz-helper` and 180 MB for the virtual machine process.

**Not covered.** A clean user account, logging out and restarting the Mac, any other Mac or macOS version, and a laptop that sleeps with machines running.

## Recorded run of the Windows host (2026-12-24)

Runs by hand and with scripts in one virtual machine on one day, on the branch that added the Windows host. There is no Windows archive yet: the programs were development builds cross-compiled on Linux, copied into one directory with QEMU and the guest files.

**Machine.** Windows Server 2025, build 26100, itself a virtual machine with 2 processors and 3 GB of memory on an Intel Core i5-10500T. It was reached over SSH and had no desktop session. Every guest ran under two hypervisors, so its times say nothing about a real computer.

| What | Result |
| --- | --- |
| QEMU conformance with real guests, WHPX and `nestlet-net` | 8 cases passed; the rest report a capability this run lacks, as on macOS |
| `daemon install`, `status`, `stop`, `start`, `restart`, as an administrator and as a standard user | pass; no command asked for administrator permission |
| `run --rm alpine`, exit status, `exec`, 300,000 binary bytes to a file | pass; the file has the exact size |
| Interactive shell in a pseudo console: size, Ctrl-C, Ctrl-Z, `ñ`, a closed connection | pass; Ctrl-C ended only the program in the guest |
| `--network`: HTTP to the internet; port 22 of the host through the gateway | the first passed, the second got no answer |
| `stop`, `start` and `exec` on a kept machine, also across a stop of the host with the machine running | pass; the file written before is there |
| `rm` right after `stop`, five times | pass; no directory or process left |
| `snapshot`, `run --snapshot` after a restart of the host, `fork` with a lease of 120 s | pass; a change in the copy did not reach the original |
| `nestletd` killed with two running machines and a stopped one | no process of theirs left after 0.2 s; the next host had only the stopped one, and it started with its file |
| Refusals: volumes, memory snapshots, `update` | pass, nothing left behind |
| A second user of the same Windows | could not read the first one's state directory or open the pipe |

The unit tests of `nestlet-vmm` and `nestlet-runtime`, and `cli_signin` and `cli_console`, passed there too. They cover what the machine could not show: the Windows feature disabled, permissions opened by hand, a host that does not start, the end of a session, a pipe created by another user and an antivirus that holds new files open. In those tests the hypervisor check, the end of the session and the antivirus are simulated.

### The release archive on a clean account

On the same day and virtual machine (Windows Server 2025 Standard Evaluation), with the Windows archive built by `bun run release:windows-archive` on the branch that added it, not yet with a published release. The account was new, a standard user without administrator permission. `install.ps1` took the archive from a local server. The check of `store` was added after the other tests: the update, `run`, `start` and the permissions ran with it, the rest with the archive before.

| What | Result |
| --- | --- |
| `install.ps1`, `daemon install`, `run --rm alpine uname -s` | pass; no step asked for administrator permission |
| `install.ps1` again while the host runs, then `daemon install` | pass; the kept machine started with its file |
| `--network`: `apk add`; a package kept by `snapshot` and `run --snapshot` after a restart of the host; `fork` | pass; a change in the copy did not reach the original |
| Binary output to a file | pass; the exact bytes |
| Refusals: volumes, a memory snapshot, `update` | pass; the machine kept running |
| `nestletd` killed with two running machines and a stopped one | no process of theirs left after 0.3 s; the next host had only the stopped one |
| Windows restarted with a kept machine stopped, and again with it running | pass; the host started at sign-in without a window, and the machine started with its files |
| From a guest: ports of the gateway, and TCP and UDP packets forged for `127.0.0.1`, for `0.0.0.0`, for the gateway and from the gateway's address | nothing reached a listener on every address of the host; only DNS answers on the gateway. Packets for the host's local network address arrived, as they should |
| Another user, and the network, opening the pipe | access denied |
| The state directory, or `store` inside it, opened to other users | the host does not start, and starts after the two commands it gives |
| TypeScript SDK with Node 24, as an administrator: start, `exec`, files, forward; and without an endpoint | pass; the forward answers on `127.0.0.1` and is closed on the other address |

`run --rm alpine true` took 24 to 26 s under the two hypervisors. An idle host used 17 MB of memory.

### The published release `v0.7.4-dev.1` on a clean account

On the same day and virtual machine, with a second new standard account. `install.ps1` came from the release and downloaded its archive from GitHub.

| What | Result |
| --- | --- |
| `install.ps1`, `daemon install`, `run --rm alpine uname -s` | pass without administrator permission; the installation took 7 s |
| `--network`: `apk add`; a package kept by `snapshot` and `run --snapshot` after a restart of the host; `fork` | pass; a change in the copy did not reach the original |
| Binary output to a file; refusals of volumes, a memory snapshot and `update` | pass |
| `daemon stop` with a machine running | it warned, and no process was left |
| `nestletd` killed with two running machines | no process of theirs left after 0.2 s, and the next host did not list them; in a second run, a stopped machine stayed with its file |
| Windows restarted with a kept machine running | pass; the host started at sign-in, and the machine started with its file |
| From a guest: the ports of the gateway, and TCP and UDP packets forged for `127.0.0.1`, `0.0.0.0` and the gateway, also from the gateway's address | nothing reached a listener on every address of the host; only DNS answers on the gateway. Packets for the host's local network address arrived, as they should |
| Another standard user, an administrator, and the owner's credentials over the network, opening the pipe | access denied; the owner connected |
| Another standard user reading the state directory | access denied |
| The state directory, or `store` inside it, opened to another user | the host does not start and gives the two commands that repair it |
| TypeScript SDK (the 0.9.0 package before its release) with Node 24: start, `exec`, forward; and without an endpoint | pass; the forward answers on `127.0.0.1` and is closed on the other address |

`run --rm alpine true` took 25 to 26 s under the two hypervisors. An idle host used 14 MB of memory. Not repeated with this release: the update while the host runs, and interactive terminals, which only the tests cover.

**Not covered.** A real computer and its speed, Windows 11, signing out without a restart, a desktop terminal such as Windows Terminal, and a real antivirus.
