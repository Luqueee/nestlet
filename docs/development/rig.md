# nestlet-rig: real-host conformance across machines

`nestlet-rig` runs the real-host conformance scenarios of `api/conformance` (50 of them) through both SDKs (Go and TypeScript) on one or more machines, each unit being one scenario of one SDK. It replaces the former `scripts/real-sandbox.sh` and `scripts/real-conformance.sh`. It is a developer tool: nothing runs it in CI, and no node is described anywhere in the repository.

Run real conformance with `bash scripts/verify.sh real [RIG OPTIONS...]` from a checkout of this repository. This builds and runs the rig; real conformance is opt-in and can consume substantial resources on configured nodes. For diagnostics, build it with `cargo build -p nestlet-rig` and invoke the commands below directly. A node can be this machine or any machine reachable with `ssh` and a key (never a password: `BatchMode`).

## Commands

| Command | What it does |
| --- | --- |
| `nestlet-rig doctor` | Read-only check of every configured node: `/dev/kvm`, QEMU, `qemu-img`, `mkfs.ext4` and `debugfs`, unprivileged namespaces, overlayfs, the environment file and work directory, the budget against what the node has, leftover QEMU processes (reported, never killed) and, on SSH nodes, the installed `nestlet-host` and its libraries. |
| `nestlet-rig sync [--node NAMES] [--lab ENV_FILE]` | Not needed before `run`, which does this itself; for installing without running. Installs on SSH nodes `bin/{nestlet-rig,nestlet-host,nestlet-conformance-go}` and `api/conformance/` under the node's work directory. With `--lab ENV_FILE` it also copies the pieces of the lab that file points at and writes the node's environment file with their paths. |
| `nestlet-rig run [--sdk go,ts] [--only TEXT] [--node NAMES] [--report-dir DIR] [--timeout-s N]` | Runs the scenarios (`--only` is a substring of the id, `--timeout-s` bounds one unit, default 300). |
| `nestlet-rig sandbox -- COMMAND` | What each unit runs under: a private user, mount and PID namespace with a copy-on-write view of the lab store (`NESTLET_SYSTEM_DISK_STORE`), a fresh image catalog, build directory and temporary directory, and a copy of `NESTLET_CACHE_DIR`. Nothing in the lab store changes and every process inside, QEMU included, ends with the command. |
| `nestlet-rig agent` | Started by `run` over SSH on a remote node; not for direct use. |

`run` prepares everything by itself: it builds the Go runner (`go build -buildvcs=false -trimpath`), runs `npm run build` in `sdks/typescript` for TypeScript, builds a **release** `nestlet-host` (`cargo build --release`; a debug build verifies the 1 GiB system disk so slowly that starts time out) unless `NESTLET_HOST_BIN` is set in the calling shell, and installs the binaries, `api/conformance/` and the lab on every SSH node with rsync (only changed files travel). The lab is taken from the environment file of the first local node. The local node always uses that host binary, whatever its environment file exports. A node whose installed binaries still differ afterwards is refused as a safety check.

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
| `NESTLET_RIG_STATE` | directory for the duration history and default reports (default: the user's state directory) |

A missing, unparsable or inconsistent variable stops the run before anything starts and names the variable. `sync --lab` takes a local environment file of the lab (the one `run` uses for the local node) and reads it in a clean environment.

## Capacity

A node runs `min(CPUS / 2, MEMORY_MB / 1536)` units at once. The numbers are a budget, not a measurement: a scenario VM is 2 vCPU and 1 GiB but is idle most of the time (resident size 120 to 400 MiB), so a node that is used for nothing else can be given more than it has (`doctor` then reports the budget as above what the node has) and a CPU graph below 50 % means the budget is too small. The right value is whatever gives the shortest run without start timeouts; measure it.

## Results

`run` prints failed scenarios with the tail of the runner's output, then a line per SDK and the units per node and wall time, and writes `<report-dir>/<sdk>.json` in the format the runners write, plus `node` and `retried` on each outcome and an `incomplete` list.

| Exit | Meaning |
| --- | --- |
| 0 | every unit passed or was skipped for a stated reason |
| 1 | a scenario failed |
| 2 | the run is incomplete (work no node could run, a node was refused, bad configuration); this wins over 1 |

A failed scenario is not retried. A unit whose SSH connection dropped is run again on another node, at most twice, and marked `retried`. Units start longest first, from the durations of the previous run.

## What a node needs

- `/dev/kvm` usable by the SSH user, `qemu-system-x86_64` and `qemu-img` on `PATH`, `mkfs.ext4` and `debugfs` (e2fsprogs; `sync` adds the sbin directories to `PATH` in the environment file), `rsync`, `unshare`, and unprivileged user namespaces with overlayfs (Linux 5.11 or later).
- A glibc at least as new as the one `nestlet-host` was built against (the highest symbol is checked by `doctor` through `ldd`).
- A lab that is **portable to its CPU**: everything that runs inside a guest (the agent, `nestlet-oci-prepare`, the `init` and `process` of the initramfs) must be built for musl. A static glibc binary linked on a CPU-tuned distribution (CachyOS `znver4`, for example) contains AVX-512 in its startup code and dies with an invalid opcode on a CPU without it. `crates/nestlet-runtime/tests/fixtures/system-disk/build.sh` refuses such an agent.
- Free memory of at least the budget; a shared machine should be given a budget small enough to leave it alone.

## Known limits

- The TypeScript runner runs only on the local node.
- Scenarios are assumed independent of each other.
- Several scenarios pull images from Docker Hub. Anonymous pulls are limited to 100 per hour per address: many full runs in a row exhaust it and those scenarios then fail with `unavailable` on `images.pull`.
- Loss of a node in the middle of a unit is covered by tests with scripted agents, not by a real network failure.
- NAT and bridge scenarios need a prerequisite that the lab does not have and are skipped by the runners.
