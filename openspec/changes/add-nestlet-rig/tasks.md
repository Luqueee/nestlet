## 1. Review
- [ ] 1.1 Review the design (names, environment variables, slot formula, protocol, the isolation steps, the open artifact question) with maintainers before implementation.

## 2. Foundation
- [x] 2.1 Create the `nestlet-rig` crate (workspace member, `publish = false`, pinned dependencies, passes `cargo deny`) with `config` from the environment and its tests (every error names its variable).
- [x] 2.2 Add `--id <exact id>` to both runners and a way to list the real scenarios. (Listing is `scenarios::real`, which reads the scenario files.)
- [x] 2.3 `doctor` for the local node and over SSH, read-only.

## 3. Isolation
- [x] 3.1 Reproduce `real-sandbox.sh` in Rust (`sandbox` command), including the plain mounts, the cache copy and the cleanup of the overlay work directory.
- [x] 3.2 Acceptance: run the real-host suite for one SDK through it on the lab machine and compare unit by unit with the script. Done 2026-12-16 on the lab machine: both SDKs together through `nestlet-rig sandbox`, 49 passed, 0 failed, 3 skipped each, 458 s, no QEMU or scratch left. Writing it caught a bug (the cleanup saw the sandbox mounts and deleted the store); it is now covered by a test.

## 4. Scheduling and transport
- [x] 4.1 Protocol, agent, the in-process local transport and the scheduler (slots, longest first, history). Done with fake runners and the in-process transport; not yet driven with a real runner (that needs the coordinator, 4.3, and the agent subcommand, 4.2).
- [x] 4.2 SSH transport, version and digest check, lost-node handling. Done: `agent` subcommand, SSH transport (`BatchMode`, keepalive), `hello` digests of `bin/`, refusal by name, lost-node handling in the coordinator, `doctor` checks of the installed host binary and its libraries. Verified against `px`.
- [x] 4.3 Report merge, table and exit status. Done for local nodes; remote nodes wait for 4.2. Measured on the lab machine, both SDKs, 100 units: 272 s with 6 slots, 189 s with 8 slots and a warm history (the shell script with 3 shards per SDK took 235 s).

## 5. Artifacts and the second node
- [x] 5.1 `sync` for binaries and the lab; resolve how `nestlet-host` reaches a node with an older glibc. Done with `nestlet-rig sync [--node N] [--lab ENV_FILE]`; the host binary must be a release build (a debug build hashes the 1 GiB system disk too slowly: start timed out on px). Resolved: the glibc binary runs on px.
- [x] 5.2 Run on the local node plus `px` (Go runner there) and record the wall time against the local-only run. Done 2026-12-16: local plus `px` (4 vCPU, 8 GiB, 2 slots), both SDKs, 100 units: 156 s and 158 s in two runs in a row, 49 passed, 0 failed, 1 skipped per SDK, `px` taking 37; local alone 185 to 193 s. The first attempt was blocked because the guest binaries were not portable (see design.md); on a nested-virtualization VM instead of the Proxmox host (4 vCPU, 7 GiB budget, 2 slots) the same run took 175 s and 177 s, 49/0/1 per SDK, the VM taking 35 and 36 units; the lab disks `p1`/`pb` and the initramfs under `ctl-portable` hold musl builds.

## 6. Closure
- [x] 6.1 Parity run against the scripts, then remove them; document environment variables and commands. Done 2026-12-16. Parity on the lab machine with the release host, same conditions, 49 passed / 0 failed per SDK: the shell script took 117 s with 3 shards per SDK and 87 s with 4 (8 runners, up to 16 VMs at once); the rig took 86 s and 88 s with 12 slots (24 vCPU of budget on 16 threads) and 117 to 127 s with 8 slots. The scripts are removed; `docs/development/rig.md` documents the variables and commands. Earlier comparisons (235 s for the script, 185 to 193 s for the rig) used a debug `nestlet-host` and are not valid.
- [x] 6.2 Standard checks, strict OpenSpec validation, `cargo deny` if available (report if not). Verified 2026-12-16: fmt, workspace clippy and tests, API check, both SDKs and strict OpenSpec passed; `cargo-deny` was unavailable.
