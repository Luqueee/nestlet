## 1. Host

- [x] 1.1 `--system` flag and mode: root check, ignore `XDG_*`/`HOME`, `/etc/nestlet/host.json` ownership check, system locations, socket modes
- [x] 1.2 Attach the peer uid to each connection; refuse unreadable credentials; user hosts keep `only_host_user`
- [x] 1.3 `Caller` in every handler; resolve machines, snapshots, volumes by owner; list filtering; `NOT_FOUND` for others'
- [x] 1.4 Schema 3: per-owner name uniqueness for machines and volumes; migration test from schema 2
- [x] 1.5 Kept machines restore their stored owner; volume and quota code uses the caller
- [x] 1.6 Image tag owners in `tags.json`; permission rules for load/build/publish/tag/remove/prune/pull
- [x] 1.7 `max_machines_per_user`, `volume_quota_bytes_per_user`

## 2. Setup and clients

- [x] 2.1 `nestlet setup` system mode (root checks, binary copy, assets, units, reruns), `--user` as today, refusal without root
- [x] 2.2 CLI discovery: system socket first with root-ownership check
- [x] 2.3 TypeScript and Go discovery likewise; private hosts stay user hosts

## 3. Verification

- [x] 3.1 Unit tests: ownership resolution, schema 3 migration, tag rules, limits
- [x] 3.2 Real QEMU tests of the user host unchanged (20/20); the system host cannot run in a test as a non-root user, so it was exercised on the VM with two users
- [x] 3.3 Two callers: decided against a conformance scenario, because the runners have one caller and the fake host no uids. Unit tests with two uids and two real users on a VM cover it
- [x] 3.4 Clean VM: `sudo nestlet setup`, two users, isolation, restart of the unit (`nestlet setup --user` after it not re-checked)
- [x] 3.5 Rig on both nodes; musl build; `scripts` checks; `openspec validate --all --strict`

## 4. Docs

- [x] 4.1 `docs/runtime/README.md` system section (model, limits, narrowing the socket), `docs/machines/README.md` sensitive artifacts, CLI and SDK READMEs (`setup`, discovery)
