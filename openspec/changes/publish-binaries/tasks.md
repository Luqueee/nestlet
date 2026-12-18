# Tasks

## 1. Version 0.2.0
- [x] 1.1 Bump the crates and the `=` pins, update `Cargo.lock`
- [x] 1.2 Rebuild the guest assets, repin `guest-assets.json`, `guest:check`

## 2. Binaries
- [x] 2.1 `scripts/release/binaries.ts` (`release:binaries`): static musl, stripped, remapped, deterministic tarball and `.sha256`
- [x] 2.2 Use `getrandom(2)` for the CLI's request id on Linux (musl has no `getentropy` in libc)
- [x] 2.3 Build twice, `cmp`, check `file`/`ldd`

## 3. Installer
- [x] 3.1 `install/install.sh` with `NESTLET_VERSION`, `NESTLET_INSTALL_DIR`, test-only `NESTLET_DOWNLOAD_BASE`
- [x] 3.2 Test against a local HTTP server: success, digest mismatch, unsupported architecture

## 4. Workflow and docs
- [x] 4.1 `binaries` job and publication of the tarball, checksum and `install.sh` in `guest-assets.yml`
- [x] 4.2 README and `docs/development/README.md`

## 5. Publish
- [ ] 5.1 Publish v0.2.0 and verify install on a clean machine
