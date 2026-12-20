## 1. Host

- [ ] 1.1 `--system` flag and mode: root check, ignore `XDG_*`/`HOME`, `/etc/nestlet/host.json` ownership check, system locations, socket modes
- [ ] 1.2 Attach the peer uid to each connection; refuse unreadable credentials; user hosts keep `only_host_user`
- [ ] 1.3 `Caller` in every handler; resolve machines, snapshots, volumes by owner; list filtering; `NOT_FOUND` for others'
- [ ] 1.4 Schema 3: per-owner name uniqueness for machines and volumes; migration test from schema 2
- [ ] 1.5 Kept machines restore their stored owner; volume and quota code uses the caller
- [ ] 1.6 Image tag owners in `tags.json`; permission rules for load/build/publish/tag/remove/prune/pull
- [ ] 1.7 `max_machines_per_user`, `volume_quota_bytes_per_user`

## 2. Setup and clients

- [ ] 2.1 `nestlet setup` system mode (root checks, binary copy, assets, units, reruns), `--user` as today, refusal without root
- [ ] 2.2 CLI discovery: system socket first with root-ownership check
- [ ] 2.3 TypeScript and Go discovery likewise; private hosts stay user hosts

## 3. Verification

- [ ] 3.1 Unit tests: ownership resolution, schema 3 migration, tag rules, limits
- [ ] 3.2 Real QEMU tests with two uids against a system host (needs root or user namespaces; fall back to the VM)
- [ ] 3.3 Conformance scenario with two callers in both runners (or documented as real-only)
- [ ] 3.4 Clean VM: `sudo nestlet setup`, two users, restart of the unit, `nestlet setup --user` still works
- [ ] 3.5 Rig on both nodes; musl build; `scripts` checks; `openspec validate --all --strict`

## 4. Docs

- [ ] 4.1 `docs/runtime/README.md` system section (model, limits, narrowing the socket), `docs/machines/README.md` sensitive artifacts, CLI and SDK READMEs (`setup`, discovery)
