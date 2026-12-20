## 1. Engine artifact

- [x] 1.1 Prove a static musl QEMU (`x86_64-softmmu`, KVM, q35, virtio) boots the guest assets and passes the real suite; decide static or loader fallback
- [x] 1.2 `scripts/engine/build.sh` and `pack.sh`: static `qemu-system-x86_64`, `qemu-img`, `passt`, `mkfs.ext4`, `debugfs`, OVMF, host and guest assets, `NOTICE`, `SOURCES.txt`; reproducible
- [x] 1.3 `.github/workflows/engine.yml`: build, checksum, attest and upload to the release with the source tarballs

## 2. Host

- [x] 2.1 `--engine DIR` / `NESTLET_ENGINE`: tools, firmware and guest assets looked up in the engine first; `mkfs.ext4` through `mkfs.ext4`
- [x] 2.2 Guest assets in the engine verified against the compiled-in digests
- [x] 2.3 Unit tests for the lookup order; real suite and rig with an empty `PATH`

## 3. SDKs

- [x] 3.1 TypeScript: `@nestlet/engine-linux-x64` package, resolution after `PATH`, typed setup error unchanged when absent
- [x] 3.2 Go: `engine.go` download, SHA-256 before extraction, atomic extraction, concurrent first use, offline error
- [x] 3.3 Conformance scenario without a system install, in both runners
- [x] 3.4 `release:prepare` pins the engine version and digest; SDK release checks the engine exists

## 4. Verification and docs

- [x] 4.1 Clean VM with QEMU, passt, OVMF and e2fsprogs removed: a TypeScript script and a Go program each start a machine
- [x] 4.2 Size of the engine and of the npm package measured and reported
- [x] 4.3 Owner approves the licenses and the source offer
- [x] 4.4 Docs: SDK READMEs, installation, versioning table
