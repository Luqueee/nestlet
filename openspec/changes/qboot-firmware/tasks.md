# Tasks

## 1. The guest asset

- [x] 1.1 Build `qboot.rom` in `guest:build` for x86-64 from the pinned source, and add it to the manifest, the pin and the check. Verify with two builds that give the same digest, and with `bun test` in `scripts`
  - Two `guest:build` runs, with the published 0.7.11 kernel reused, gave the pinned `qboot.rom`; `guest:check` matched the five files. `bun test`: 80 passed, 7 skipped.
- [x] 1.2 Add it to the guest files that hosts install and verify, on Linux and Windows, and to the engine. Verify with `cargo test -p nestlet-runtime`, including an engine whose `qboot.rom` was changed
  - `cargo test -p nestlet-vmm -p nestlet-runtime`: 704 passed, 59 ignored. A real host with `--engine` and the engine of the SDK both refused a changed `qboot.rom`.
- [x] 1.3 Publish it with its provenance, licence and source in the host release, the engine and the Windows archive. Verify with the release tests in `scripts/test`
  - `engine:pack` and the Windows archive ran for real with stand-in licence lists of the third-party programs; the five files, NOTICE, SOURCES.txt and the source were in them.

## 2. The boot

- [x] 2.1 Pass `-bios` for direct boots on Linux hosts, and seal the file for the engine of the SDKs. Verify that a system disk machine and a Windows host keep their arguments, with `cargo test -p nestlet-vmm`
  - The launch arguments have a test. The host type checks for Windows and macOS. No system disk machine was booted.
- [x] 2.2 Update the guest files and the firmware in `docs/runtime/README.md` and `docs/development/README.md`. Verify with the checks in `README.md`

## 3. Integration

- [ ] 3.1 Run the checks in `README.md`, `bun run test:vm` on Linux with KVM and `npm run test:embedded`. Include Docker, and a start with the QEMU that Debian 13 packages
- [x] 3.2 Measure 20 interleaved starts per side, before and after, with a host service and with the engine of the SDKs, and record the medians in the pull request
  - alpine, 1 vCPU, 512 MiB, no network, against the published 0.7.11, which also lacks the faster `qemu-img` wait. Host service: 229 ms before and 182 ms after. Engine of the SDK: 318 ms and 186 ms.
