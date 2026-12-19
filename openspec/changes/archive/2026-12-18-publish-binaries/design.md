# Design

## Decisions

- **One workflow.** The binaries job is added to `guest-assets.yml` instead of a second workflow: both publish into the same release, and two workflows would race to create it. The release job needs both jobs, so a tag publishes everything or nothing. Cost: pull requests that change the runtime crates also rebuild the guest assets.
- **Same toolchain as the guest agent.** `cargo zigbuild --locked --release --target x86_64-unknown-linux-musl` with zig 0.14.1, `--remap-path-prefix` for the checkout, scratch and cargo home, `-C strip=symbols`, `CARGO_INCREMENTAL=0`, `SOURCE_DATE_EPOCH`. The host has no OpenSSL: registry HTTPS is rustls with `aws_lc_rs`, which zig's C compiler builds.
- **Deterministic tarball.** Members `README`, `bin/nestlet`, `bin/nestlet-host` in sorted order, owner 0:0, fixed mtime, `gzip -n`. Verified by building twice with different `--out` and `--work` directories and comparing with `cmp`. The binaries embed `guest-assets.json`, so the guest assets are pinned first.
- **Checksum file per tarball.** `SHA256SUMS` already names the guest assets in the release; the tarball's digest is `<tarball>.sha256` so neither file replaces the other.
- **No LICENSE in the tarball:** the repository has none yet; the tarball holds a short `README`.
- **Install script.** POSIX `sh`, no Bun. It resolves the latest release through the redirect of `/releases/latest` (asset names carry the version), verifies before extracting anything into the target, installs with a rename so a running binary is replaced safely. `NESTLET_DOWNLOAD_BASE` exists for tests only and requires `NESTLET_VERSION`.
- **getrandom.** `libc::getentropy` does not exist for musl in the libc crate; Linux uses `getrandom(2)` (atomic for 16 bytes), other Unixes keep `getentropy`.

## Risks

- `/releases/latest` points at `v0.1.0` (no binaries) until `v0.2.0` is published.
- Only x86-64 Linux is built; the installer refuses everything else.
