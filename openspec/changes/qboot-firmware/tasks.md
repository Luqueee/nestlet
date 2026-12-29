# Tasks

## 1. The guest asset

- [ ] 1.1 Build `qboot.rom` in `guest:build` for x86-64 from the pinned source, and add it to the manifest, the pin and the check. Verify with two builds that give the same digest, and with `bun test` in `scripts`
- [ ] 1.2 Add it to the guest files that hosts install and verify, on Linux and Windows, and to the engine. Verify with `cargo test -p nestlet-runtime`, including an engine whose `qboot.rom` was changed
- [ ] 1.3 Publish it with its provenance, licence and source in the host release, the engine and the Windows archive. Verify with the release tests in `scripts/test`

## 2. The boot

- [ ] 2.1 Pass `-bios` for direct boots on Linux hosts, and seal the file for the engine of the SDKs. Verify that a system disk machine and a Windows host keep their arguments, with `cargo test -p nestlet-vmm`
- [ ] 2.2 Update the guest files and the firmware in `docs/runtime/README.md` and `docs/development/README.md`. Verify with the checks in `README.md`

## 3. Integration

- [ ] 3.1 Run the checks in `README.md`, `bun run test:vm` on Linux with KVM and `npm run test:embedded`. Include Docker, and a start with the QEMU that Debian 13 packages
- [ ] 3.2 Measure 20 interleaved starts per side, before and after, with a host service and with the engine of the SDKs, and record the medians in the pull request
