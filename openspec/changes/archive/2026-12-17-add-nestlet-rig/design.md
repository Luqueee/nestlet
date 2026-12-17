# Design

## Shape

One crate, `crates/nestlet-rig`, `publish = false`, binary `nestlet-rig`:

| Command | Does |
| --- | --- |
| `doctor` | read-only check of every configured node: reachable, KVM, QEMU, namespaces and overlay, free memory, binaries present and matching; prints what to fix |
| `sync` | optionally installs artifacts on remote nodes without running scenarios |
| `run` | prepares selected remote nodes and runs the scenarios: `--sdk go,ts`, `--only TEXT`, `--report-dir DIR` |
| `agent` | what a remote node runs: reads commands on stdin, writes events on stdout |
| `sandbox` | internal: the isolation helper a unit runs under |

Modules: `config` (environment), `protocol` (JSON lines), `scheduler`, `transport` (local channel, `ssh`), `agent`, `sandbox`, `artifacts`, `report`.

## Configuration: environment only

`NESTLET_RIG_NODES=local,px` lists node names (letters, digits, `_`). For each name `N` (upper-cased):

| Variable | Meaning |
| --- | --- |
| `NESTLET_RIG_NODE_<N>_SSH` | the SSH destination; absent for the node that is this machine |
| `NESTLET_RIG_NODE_<N>_CPUS` | vCPU the rig may use on the node |
| `NESTLET_RIG_NODE_<N>_MEMORY_MB` | memory the rig may use |
| `NESTLET_RIG_NODE_<N>_RUNNERS` | `go`, `ts` or `go,ts` |
| `NESTLET_RIG_NODE_<N>_ENV_FILE` | a file on the node that exports the lab's `NESTLET_*` variables (the file the real tests already use) |
| `NESTLET_RIG_NODE_<N>_WORKDIR` | where the rig keeps binaries and scratch on the node |

Unset, unparsable or inconsistent values stop the run before any work starts, naming the variable. There are no defaults that name a machine. `NESTLET_RIG_STATE` (default: the user's state directory) holds the duration history.

## Scheduling

- A unit is `(sdk, scenario id)`, taken from the scenarios of `api/conformance` that declare the `real` host. The runners gain `--id <exact id>` (the existing `--only` is a substring).
- Units are sorted by the last recorded duration, longest first, unknown ones first; every free slot takes the next unit (a shared queue, not a split decided up front).
- A node's slots are `min(CPUS / 2, MEMORY_MB / 1536)`: a scenario VM is 2 vCPU and 1 GiB, and its observed resident size is below that, so this is conservative. With 4 vCPU and 8 GB the budget on `px` gives 2 slots.
- Slots limit the number of concurrent units. No cgroup CPU or memory limits are implemented.
- Scenarios are assumed independent. The sharded runs so far (modulo split, 3 shards per SDK) passed with that assumption; a scenario that needs another's state is a bug in the scenario.
- A unit that fails is not retried. A unit whose node is lost (SSH dropped, agent died) is put back and runs on another node, at most twice, and is marked `retried` in the report.

## Protocol

JSON lines over the agent's stdin/stdout, versioned with a `hello` that carries the protocol version, the node's `rig` revision and its runner binaries' digests. A mismatch refuses the node. Messages:

- coordinator to agent: `run {unit, sdk, scenario, timeout_ms}`, `cancel {unit}`, `shutdown`;
- agent to coordinator: `hello`, `started {unit}`, `log {unit, text}` (the tail, 16 KiB, of the runner's combined stdout and stderr, once, before `result`), `result {unit, outcome}` where `outcome` is the runner's own per-scenario JSON. A unit is *lost* when the stream ends before its `result`; the coordinator records that itself, the agent never sends it.

The local node uses the same agent code through an in-process channel, so there is one path to test. SSH is the system `ssh` with `BatchMode=yes`; host-key and identity handling stay in the user's SSH configuration.

## Isolation in Rust

Each unit runs a child of `nestlet-rig sandbox` which, without privileges: unshares user, mount and PID namespaces and maps the caller to root inside; mounts an overlay of the node's lab store (lower: the store, upper and work: scratch); mounts plain directories for the image catalog, the build directory, and one mount shared by the temporary directory and the cache (a copy of the lab cache), because the host renames between them and a rename across mounts, or of a lower-layer directory inside an overlay, fails; mounts a fresh `/proc`; points `TMPDIR`, `NESTLET_CACHE_DIR` and the image directory inside; runs the runner as PID 1's child; and removes the scratch directory, including the overlay's mode `000` work directory. These are the findings of `real-sandbox.sh`; the Rust version has to reproduce them, and a test that runs a real scenario through it is the acceptance check. As root (as on `px`) the same path works.

Dependencies are the ones the workspace already pins (`tokio`, `serde`, `serde_json`, `libc`, `rustix` with the `mount` and `thread` features added), arguments are parsed by hand like the other binaries, and `cargo deny` applies.

## Artifacts

A remote node needs, at the revision under test: the `nestlet-rig` agent, `nestlet-host`, and the Go runner (the TypeScript runner is local only). Before each run, the coordinator uses `rsync` to install the binaries and scenarios on selected SSH nodes. If a local node is configured, its environment file supplies the lab to synchronize; otherwise the remote lab must already be present. `sync --lab` can also install the lab explicitly without running. The agent's `hello` reports binary digests, and the coordinator refuses mismatches.

`nestlet-host` for a node: measured on 2026-12-16, a glibc build from the lab machine (glibc 2.44) needs at most `GLIBC_2.39` and runs on `px` (Debian 13, glibc 2.41) with no other missing library, so the first version copies that binary as is. `doctor` (a later change) must compare the binary's highest required glibc symbol version with the node's glibc and say so. A static musl build was made to work only with a patched copy (`getentropy` is missing from the `libc` crate on musl, and there is no musl C compiler on the lab machine); it is a fallback for a node with an older glibc, not the plan. Building on the node is not possible (no toolchain, and the node is shared).

Installed layout on a node (`nestlet-rig sync`): `<workdir>/bin/{nestlet-rig,nestlet-host,nestlet-conformance-go}`, `<workdir>/api/conformance/`, and with `--lab ENV_FILE` the pieces the lab environment file points at under `<workdir>/lab/<variable>/`, with an environment file rewritten to those paths (only the system and build disks the tests name are copied from the store). `hello` carries the digests of `bin/`; the coordinator refuses a node whose files differ from the local ones. `nestlet-host` must be a release build.

Portability of the guest binaries: the lab machine's glibc is a CPU-tuned distribution build (CachyOS `znver4`), so a `+crt-static` glibc binary linked there contains AVX-512 in its startup code (`vmovdqu8 %zmm0` right after the `_dl_auxv` store, confirmed by mapping the guest's trap address to the instruction) and dies with an invalid opcode on a CPU without it, such as `px`'s. Everything that runs in a guest (the agent, `nestlet-oci-prepare`, the C `init` and `process`) must therefore be built for musl; `build.sh` refuses an agent with AVX-512 code. A node can only run a scenario whose disks and initramfs are portable.

## Failure handling and cleanup

A cancelled or timed-out unit has its sandbox's PID 1 killed, which takes every QEMU and runner process inside with it; a node that disappears leaves its agent's children to the same mechanism (the agent exits on stdin EOF). `doctor` reports leftover QEMU processes outside any sandbox rather than killing anything.

## Exit status

0: every unit passed or was skipped for a stated reason. 1: at least one scenario failed. 2: the run could not complete for lack of nodes or capacity, or a node was refused.

## Risks

- Namespaces plus overlay in Rust are the riskiest part; the shell script is the oracle, and the acceptance test compares results unit by unit.
- A shared machine (`px` also runs other VMs): the configured budget only controls slots, so a mistake in the numbers can affect other workloads. `doctor` reports budgets above available memory or CPU, but `run` does not enforce those checks.
- The duration history makes scheduling better, not correct: a stale or missing history only costs time.
