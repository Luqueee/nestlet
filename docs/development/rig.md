# nestlet-rig: real-host conformance across machines

`nestlet-rig` runs the real-host conformance scenarios of `api/conformance` (50 of them) through both SDKs (Go and TypeScript) on one or more machines, each unit being one scenario of one SDK. It replaces the former `scripts/real-sandbox.sh` and `scripts/real-conformance.sh`. It is a developer tool: nothing runs it in CI, and no node is described anywhere in the repository.

Run real conformance with `cd scripts && bun run test:rig [RIG OPTIONS...]` from a checkout of this repository. This builds and runs the rig; real conformance is opt-in and can consume substantial resources on configured nodes. For diagnostics, build it with `cargo build -p nestlet-rig` and invoke the commands below directly. A node can be this machine or any machine reachable with `ssh` and a key (never a password: `BatchMode`).

## Commands

| Command | What it does |
| --- | --- |
| `nestlet-rig doctor` | Read-only check of the coordinator (`cargo`, the musl Rust target, a musl linker or Zig with `cargo-zigbuild`, a workload compiler) and of every configured node: `/dev/kvm`, QEMU, `qemu-img`, `mkfs.ext4` and `debugfs`, `rsync`, `cpio`, `gzip`, `tar`, `jq`, `sha256sum`, `timeout` (and `flock` on SSH nodes), unprivileged namespaces, overlayfs, the environment file and work directory, the budget against what the node has, leftover QEMU processes (reported, never killed) and, on SSH nodes, the installed `nestlet-host` and its libraries (and those of `nestlet-host-fault` when one is installed). |
| `nestlet-rig sync [--node NAMES] [--lab ENV_FILE] [--faults]` | Not needed before `run`, which does this itself; for installing without running. Installs on SSH nodes `bin/{nestlet-rig,nestlet-host,nestlet-conformance-go}` and `api/conformance/` under the node's work directory; with `--faults` also `bin/nestlet-host-fault` (without it, a copy left by an earlier run is removed). With `--lab ENV_FILE` it also copies the pieces of the lab that file points at and writes the node's environment file with their paths. |
| `nestlet-rig run [--sdk go,ts] [--only TEXT] [--node NAMES] [--report-dir DIR] [--timeout-s N]` | Runs the scenarios (`--only` is a substring of the id, `--timeout-s` bounds one unit, default 300). |
| `nestlet-rig sandbox -- COMMAND` | What each unit runs under: a private user, mount and PID namespace with a copy-on-write view of the lab store (`NESTLET_SYSTEM_DISK_STORE`), a fresh image catalog, build directory and temporary directory, and a copy of `NESTLET_CACHE_DIR`. Nothing in the lab store changes and every process inside, QEMU included, ends with the command. |
| `nestlet-rig agent` | Started by `run` over SSH on a remote node; not for direct use. |

`run` builds the host, Go runner and current portable guest binaries before scheduling scenarios. It prepares isolated copies of the configured system and build disks and the image initramfs, verifies them by booting guests, and caches validated results by their inputs. The configured disks and initramfs are not changed. `NESTLET_HOST_BIN` selects an existing host binary but does not disable guest preparation. Host and guest Rust builds use locked, offline dependencies; Go module downloads are disabled.

When the scenarios selected include `faults.*` (the default selection does), `run` also builds the host a second time with `--features fault-injection` into its own target directory (`target/fault-injection`, so the default host's output is never replaced), copies it privately, checks (when a local node is selected) that the default host refuses a configuration holding `system.faults` before serving, installs the copy on every SSH node as `bin/nestlet-host-fault` (its digest is verified like the others) and exports it to the runners on every node as `NESTLET_FAULT_HOST_BIN`. `NESTLET_HOST_BIN` stays the default build and runs every other scenario. `NESTLET_FAULT_HOST_BIN` set in the coordinator's environment selects an existing fault host instead of building one. The fault host is test-only: never deploy it.

When a selected local node is available, the rig syncs its prepared lab to selected SSH nodes and checks the copied disk, installed initramfs and OCI archive digests. With SSH-only selection, each node prepares its own configured lab using the guest binaries built by the coordinator. Preparation and its validation use one guest at a time; `--timeout-s` bounds each preparation or validation command as well as a scenario. If an old agent cannot update itself, preparation fails with a diagnostic instead of using stale fixtures.

Synced labs use a separately managed remote cache. The rig protects copies while workers use them and removes older inactive complete copies after a run, keeping the two newest inactive copies. Active copies, unmarked old copies, the local prepared cache and configured inputs are never removed by this cleanup. Cache cleanup failures are reported. Remote nodes need `flock`.

Concurrent runs on one coordinator use separate TypeScript builds, agent scratch directories and reports. The next run cleans up marked, inactive run directories left by an interrupted coordinator; active directories remain protected. Remote sync is coordinated only between runs sharing the same coordinator state directory, not between different coordinators or state directories.

## Configuration: environment variables only

`NESTLET_RIG_NODES` lists the node names (letters, digits, `_`). For each name `N`, in upper case:

| Variable | Meaning |
| --- | --- |
| `NESTLET_RIG_NODE_<N>_SSH` | SSH destination (anything `ssh` accepts, for example an alias of `~/.ssh/config`); absent for this machine |
| `NESTLET_RIG_NODE_<N>_CPUS` | vCPU the rig may use on the node |
| `NESTLET_RIG_NODE_<N>_MEMORY_MB` | memory the rig may use |
| `NESTLET_RIG_NODE_<N>_RUNNERS` | `go`, `ts` or `go,ts` (a remote node can only run `go`) |
| `NESTLET_RIG_NODE_<N>_ENV_FILE` | file **on the node** that exports the lab's `NESTLET_*` variables |
| `NESTLET_RIG_NODE_<N>_WORKDIR` | where the rig keeps binaries and scratch on the node (must exist) |
| `NESTLET_RIG_STATE` | directory for the duration history, the private per-run directories (`runs/`) and default reports (`reports/run-<id>/`, one per run) (default: the user's state directory) |

A missing, unparsable or inconsistent variable stops the run before anything starts and names the variable. `sync --lab` takes a local environment file of the lab (the one `run` uses for the local node) and reads it in a clean environment.

## Capacity

A node runs `min(CPUS / 2, MEMORY_MB / 1536)` units at once. The numbers are a budget, not a measurement: a scenario VM is 2 vCPU and 1 GiB but is idle most of the time (resident size 120 to 400 MiB), so a node that is used for nothing else can be given more than it has (`doctor` then reports the budget as above what the node has) and a CPU graph below 50 % means the budget is too small. The right value is whatever gives the shortest run without start timeouts; measure it.

## Results

`run` prints failed scenarios with the tail of the runner's output, then a line per SDK and the units per node and wall time, and writes `<report-dir>/<sdk>.json` in the format the runners write, plus `node` and `retried` on each outcome and an `incomplete` list. `<report-dir>/prepared-guests.json` records the prepared-lab identity for each node. For each failed scenario, `<report-dir>/logs/<sdk>-<scenario>.log` keeps the last 16 KiB of the runner's output; with the TypeScript runner that includes the host's stderr, where the host writes the text of every internal failure. If guest preparation fails, `run` exits 2 and still writes `<report-dir>/prepared-guests.json` with `failed` (`node`, `step`, `error`) and the identities `prepared` before it.

| Exit | Meaning |
| --- | --- |
| 0 | every unit passed or was skipped for a stated reason |
| 1 | a scenario failed |
| 2 | the run is incomplete (work no node could run, a node was refused, bad configuration); this wins over 1 |

A failed scenario is not retried. A unit whose SSH connection dropped is run again on another node, at most twice, and marked `retried`. Units start longest first, from the durations of the previous run.

## What a node needs

- `/dev/kvm` usable by the SSH user, `qemu-system-x86_64`, `qemu-img` and `passt` (NAT scenarios) on `PATH`, `mkfs.ext4` and `debugfs` (e2fsprogs; `sync` adds the sbin directories to `PATH` in the environment file), `rsync`, `unshare`, `cpio`, `gzip`, `tar`, `jq`, `sha256sum`, `timeout`, and unprivileged user namespaces with overlayfs (Linux 5.11 or later). Remote nodes also need `flock` but no compiler for the generated fixture.
- On the coordinator, the `x86_64-unknown-linux-musl` Rust target and either a musl linker or installed Zig and `cargo-zigbuild`; all dependencies and toolchains must already be available offline. The rig also builds its portable OCI conformance workload with a musl C compiler or Zig.
- The lab must configure `NESTLET_SYSTEM_DISK_ID`, `NESTLET_BUILD_DISK_ID` and `XDG_DATA_HOME`, an install-shaped directory holding the baseline guest files `nestlet/guest/<version>/{kernel,initramfs.cpio.gz,boot.qcow2,blank.qcow2}` (`<version>` is `nestlet-host --version`); the old `NESTLET_KERNEL`, `NESTLET_INITRAMFS`, `NESTLET_BOOT_IMAGE` and `NESTLET_BLANK_DISK` are no longer read. The prepared lab (`prepared.env`) lays the guest out the same way under its own `data/` directory (the baseline's kernel, boot image and blank disk, and an initramfs with the current agent and helper appended) and exports that directory as `XDG_DATA_HOME`; `NESTLET_CACHE_DIR` stays a separate variable. The identity of a prepared lab changed with the layout (`prepared-guest-v3`), so the first run after this change prepares again. Its disk agents need file-transfer support for the initial update; the build disk must retain the tools installed by `crates/nestlet-runtime/tests/fixtures/system-disk/build-builder.sh`. The rig generates its own OCI fixture; it does not use or change a configured `NESTLET_OCI_ARCHIVE`.
- A glibc at least as new as the one `nestlet-host` was built against (the highest symbol is checked by `doctor` through `ldd`).
- A lab that is **portable to each node's CPU**: the guest agent, `nestlet-oci-prepare` and initramfs programs must run on every selected node. Static glibc binaries built on CPU-tuned distributions may use instructions absent on another machine. The rig copies prepared labs to a separate identity-named directory and validates them on each remote node before scheduling scenarios.
- Free memory of at least the budget; a shared machine should be given a budget small enough to leave it alone.

## Known limits

- The TypeScript runner runs only on the local node.
- Scenarios are assumed independent of each other.
- Several scenarios pull images from Docker Hub. Anonymous pulls are limited to 100 per hour per address: many full runs in a row exhaust it and those scenarios then fail with `unavailable` on `images.pull`.
- Loss of a node in the middle of a unit is covered by tests with scripted agents, not by a real network failure.
- NAT and bridge scenarios need a prerequisite that the lab does not have and are skipped by the runners.
