# Development and verification

[Project overview](../../README.md) · [Runtime reference](../runtime/README.md)

Run all commands from the repository root. For the required local checks, follow [the verification sequence](#local-verification-and-ci-contract). The individual commands below are useful when diagnosing a failure.

## Prerequisites and checks

Use Rust 1.99.1 with rustfmt and clippy, pinned in `rust-toolchain.toml`, the committed `Cargo.lock`, and `protoc` 36.2 for generated protocol bindings. Set `PROTOC` to its executable if it is not on `PATH`; for reproducible agent and control fixture builds, use the separately pinned build environment in the [control fixture instructions](../../crates/nestlet-runtime/tests/fixtures/control/README.md), rather than assuming host tool versions pin their libraries. Install the toolchain and components locally with rustup for the checks below; dependency acquisition requires registry access or an existing Cargo cache. The explicit `rustup run` prevents environment variables and tool-manager shims from overriding the selected version. Run from the repository root:

```sh
rustup run 1.99.1 cargo fmt --all -- --check
rustup run 1.99.1 cargo check --workspace --all-targets --locked
rustup run 1.99.1 cargo clippy --workspace --all-targets --locked -- -D warnings
rustup run 1.99.1 cargo test --workspace --locked
rustup run 1.99.1 cargo run --locked -p workspace-inventory -- Cargo.toml architecture-policy.json
rustup run 1.99.1 cargo run --locked -p workspace-inventory -- --json Cargo.toml architecture-policy.json
```

`helpers/net` is a Go module outside the Cargo workspace: [`nestlet-net`](../../helpers/net/README.md), the network program of the systems without `passt`. The `network-helper` job of `verify.yml` tests it on Linux, macOS and Windows. `cd scripts && bun run net:build` builds it for macOS and Windows into `dist/net/<target>/`, with a `NOTICE` that holds the licences of its modules, and fails when a module has none.

Linux hosts use `passt`, but the tests with real guests can run on `nestlet-net` instead: build it with `bun run net:build x86_64-linux` and put its absolute path in `NESTLET_TEST_NETWORK_HELPER`. Debug builds of the host and the conformance suite read that variable; release builds ignore it. The tests are `host_grpc real_qemu::nat`, with the inputs of `native_cli` [below](#real-vm-verification), and `conformance forwarding`, with those of `guest-conformance`. `real_qemu_nestlet_net_stops_a_root_guest_that_forges_packets` only runs with it. No CI job runs these tests.

## Architecture policy

Register each new workspace package in `architecture-policy.json` with its classification and accountable owner. An owner is a role, not proof of human review.

The evaluation in [the tool evaluation](../../tool-evaluation/README.md) found that neither arch-lint nor cargo-deny demonstrated the directed, kind-specific workspace policy and registration checks. The existing inventory tool therefore checks only those gaps using locked Cargo metadata; cargo-deny remains responsible for the separate external dependency bans policy. No additional generic linter is selected.

`architecture-policy.json` is a strict version 1 object with `version`, `packages`, `allow` and `exceptions`. Each package has exactly `name` (the unique Cargo package name), `classification` and `owner`. Each allow has exactly `from`, `to`, `kind` (`normal`, `dev` or `build`) and `target`: `null` for an unconditional dependency or the exact target condition string reported by Cargo metadata, such as `"cfg(windows)"`. For example, `{"from":"alpha","to":"beta","kind":"normal","target":"cfg(windows)"}` permits only that particular edge, not an unconditional or Unix edge. Relationships are directed and absent permissions are denied. Each exception has exactly `rule` (`ARCH-DENIED-EDGE`), `from`, `to`, `kind`, `target`, `owner`, `reason`, and `expires` (Gregorian `YYYY-MM-DD`, valid through that UTC date). Empty text, wildcards, unknown fields, duplicates, unknown references and conflicting permissions are rejected. Unused permissions and exceptions are violations in the analyzed configuration. An exact current exception produces a pending-human-review warning; it is not approval. Integration requires verifiable human approval through a configured review platform; none exists, so exceptions are not authorized for integration.

The checker runs `cargo metadata --format-version 1 --locked` with default features and no platform filter. It examines resolved direct dependencies between workspace package identities, including renamed dependencies and the reported normal/dev/build kinds and target conditions without a target filter. Target conditions are compared as exact metadata strings, not evaluated for logical equivalence. It does not evaluate inactive optional dependencies, feature combinations other than the default, declarations absent from Cargo's resolution, external dependency policy, source semantics, build-script or proc-macro behavior. It does not offer feature or target selection; permissions needed only outside this configuration appear stale. It requires Cargo, locked dependencies and, when exceptions exist, a correct system UTC clock. Missing or invalid inputs are analysis errors, not passes.

JSON output is a versioned object with `format_version: 1`, `outcome` (`success`, `violation`, `analysis_error`), `context` and `findings`. Each finding contains `rule`, `severity`, `subject`, `message`, `remediation` and `context`; the human rendering uses the same fields. Findings are sorted by rule then serialized subject. Exit statuses are 0 for success (including pending-review warnings), 1 for policy violations, and 2 for analysis errors. Rule identifiers and this schema are the machine contract; changes require an explicit compatibility decision.

These commands exercise the local host and default feature selection only; they do not establish a supported platform matrix, portability, isolation or runtime behavior. The initial local environment is Linux. `--all-targets` refers to Cargo target types, not all platform triples. Missing tools, metadata, or locked dependencies are failures, not passes.

The `native` job of `.github/workflows/verify.yml` runs clippy and the tests that need no guest on macOS aarch64 and Windows x86-64. It leaves out `nestlet-agent`, `nestlet-rig`, `nestlet-ffi` and `nestlet-node`, which exist only on Linux. Code for one system carries a platform condition: `cfg(target_os = "linux")`, or `cfg(unix)` when macOS has it too. What differs only in how it is done goes in `nestlet_vmm::sys`. A green job means the code compiles and its tests pass, not that a host is supported there. To compile for both from Linux, install `cargo-zigbuild` and both targets, then run `cargo-zigbuild clippy --target aarch64-apple-darwin -p nestlet-runtime --all-targets` or the same with `x86_64-pc-windows-gnu`.

The policy file is per Cargo package. Module boundaries are tests: the CLI is a client of the machines API, so `cargo test -p nestlet-runtime --lib cli::boundary` fails when `cli.rs`, `cli/{args,client,copy,foreground,terminal}.rs` use a `crate::` path other than `host_grpc::machines::wire` and `install`. Only `nestlet daemon install` (`cli/setup.rs`, `cli/assets.rs`) may use host internals. Anything else the CLI needs from the host is a field of the API.

## Dependency policy

`cargo-deny` 0.22.3 is the selected pinned tool for the initial dependency bans check; `deny.toml` denies wildcard dependencies and warns about multiple versions. It does not impose a complete dependency policy. Install the exact release into a new isolated directory, not globally (requires network and build prerequisites):

```sh
TOOLS="$(mktemp -d)"
CARGO_HOME="$TOOLS/cargo-home" CARGO_TARGET_DIR="$TOOLS/target" \
  rustup run 1.99.1 cargo install --locked --root "$TOOLS" --version 0.22.3 cargo-deny
"$TOOLS/bin/cargo-deny" --version  # must report 0.22.3
RUSTUP_TOOLCHAIN=1.99.1 "$TOOLS/bin/cargo-deny" deny --locked check bans
```

A missing or wrong-version tool means the check is not verified. Advisory checks are **not verified**: no advisory database source, freshness requirement or reviewed policy is established. License checks are **not verified**: the project license and dependency license policy have not been decided. Do not report either as passing; selecting a project license, reviewing allowed dependency licenses and establishing advisory data/freshness are prerequisites. Dependency bans do not establish dependency safety.

## Local verification and CI contract

The required verification sequence uses Bun 1.4.2 (the scripts under `scripts/` have no dependencies to install), rustup with Rust 1.99.1 and its rustfmt and clippy components, cargo-deny 0.22.3, uv 0.13.17 for the Python SDK, and OpenSpec CLI 2.3.0. Install the pinned cargo-deny as above. Install OpenSpec in a separate directory with Node.js >= 22.20.0 and npm (network required):

```sh
TOOLS="$(mktemp -d)"
npm install --prefix "$TOOLS" --save-exact @fission-ai/openspec@2.3.0
export PATH="$TOOLS/node_modules/.bin:$PATH"
openspec --version  # must print 2.3.0
```

Keep the cargo-deny installation's `bin` directory on `PATH` too. This pins the CLI release, not its complete npm transitive dependency graph or binary provenance. Install the TypeScript client's locked dependencies with Node 24 and npm, then run from the repository root:

```sh
npm --prefix sdks/typescript ci --ignore-scripts
cd scripts && bun test && bun run check
```

`bun test` tests the verification scripts in an isolated temporary directory using simulated tools; it is not evidence that real tools ran. `bun run check` runs real formatting, locked compilation, Clippy, workspace tests (including architecture fixtures), dependency bans, `openspec validate --all --strict --no-interactive`, and the real architecture checker in JSON mode. It checks pinned versions and fails on missing prerequisites, failures or interruption. The checker may locally succeed with a visible pending-review warning; this is not approval. OpenSpec validation checks artifact validity, not implementation conformance. The supported analysis scope and exclusions are described above. These commands do not run the ignored real-VM smoke or verify isolation, license, advisory, other platforms or other feature configurations.

`bun run check:shell` runs ShellCheck 0.12.0 (`bun run setup:ci shellcheck` installs it in CI) over every tracked `*.sh`, `install/install.sh` included, failing on warnings and errors; CI runs it as the `shell` job.

The TypeScript client gate also runs its build, unit tests, the conformance scenario check and the scenarios against a fake host (it needs the built `nestletd`: `NESTLET_HOST_BIN`, or `target/debug/nestletd`), Oxfmt, type-aware Oxlint and package architecture checker. The lint and format rules match Luqu's OXC configuration, with paths adapted for generated code and the client's test files. The client checker validates its explicit import allowlist and public declaration surface separately from the Cargo policy.

For a future integration job, pass `--integration` to the check:

```sh
cd scripts && bun test && bun run check --integration
```

Integration mode always exits nonzero after the automated checks, even with no exceptions: no review platform or verifiable human approval is available. A pending exception is also reported. When a platform exists, an authorized human must configure required checks and actual review enforcement with verifiable approval evidence; local files, environment variables, bots and test fixtures cannot supply that evidence. The job must preserve tool versions and diagnostics, require successful completion of both commands and review enforcement, and treat missing, skipped, cancelled or interrupted required checks as non-success, not as optional or passed. Report the host and feature scope and explicitly identify unexercised platforms and configurations. `.github/workflows/verify.yml` keeps pull requests fast: three parallel jobs run formatting, Clippy and the workspace tests (`rust`), the TypeScript client gate against the real `nestletd` with no VM (`client`, which fails when `NESTLET_HOST_BIN` is missing) and OpenSpec validation (`openspec`). The full contract above (`bun test`, `bun run check` in `scripts/`, which also builds the host for that suite, so also `cargo check`, dependency bans and the real architecture checker) runs on pushes to `main` and manually, and is the only run that saves the build cache; pull requests only restore it. `bun run setup:ci` (`scripts/ci/tools.ts`) installs protoc, cargo-deny and OpenSpec at the pinned versions, checking the SHA-256 of downloaded release assets. A green pull request therefore does not cover dependency bans or the architecture checker; a green run of either kind means the checks passed on a GitHub-hosted Linux runner, is not human review and does not run the opt-in QEMU tests. No branch protection, required-check rule or review integration is configured, so nothing blocks a merge on a red run.

## Guest assets

`nestlet daemon install` downloads `kernel`, `initramfs.cpio.gz`, `boot.qcow2`, `blank.qcow2` and `qboot.rom` from the GitHub release `v<version>` of this repository and refuses any file whose size or SHA-256 differs from `crates/nestlet-runtime/guest-assets.json`, which is compiled into the binary. The files are built, not stored:

```sh
cd scripts
bun run setup:ci protoc zig zigbuild   # in CI; locally: protoc, zig 0.14.1, cargo-zigbuild, `rustup target add x86_64-unknown-linux-musl --toolchain 1.99.1`, Docker
bun run guest:build                    # dist/guest/<version>/{kernel,initramfs.cpio.gz,boot.qcow2,blank.qcow2,qboot.rom,SHA256SUMS}
bun run guest:pin                      # writes their sizes and digests into guest-assets.json
bun run guest:check                    # fails if guest-assets.json differs from dist/guest/<version>/
```

The three commands take `--arch aarch64` for the guest of a [macOS host](../runtime/README.md#macos-host): `dist/guest/<version>/aarch64/` with `kernel`, `initramfs.cpio.gz` and the raw disks `boot.raw` and `blank.raw`, pinned under `aarch64_files`. It needs `rustup target add aarch64-unknown-linux-musl --toolchain 1.99.1` as well. The disks are sparse files of up to 16 GiB, whose digest covers where their data is and its bytes. These files are not in the release on their own; the macOS archive carries them.

What goes in, all pinned: the source of [qboot](https://github.com/bonzini/qboot), the firmware of a direct boot, at the commit that QEMU uses, by SHA-256 (`scripts/guest/qboot.ts`), compiled with the builder image's `gcc` into the 64 KiB `qboot.rom` (x86-64 only); the Linux 6.12.63 tarball by SHA-256, configured by `scripts/guest/container.ts` (on x86-64, `x86_64_defconfig` with what Docker Engine needs on and the drivers of hardware no machine has off, compressed with LZ4; on arm64, `defconfig`); Rust 1.99.1 with `Cargo.lock`, zig 0.14.1 and cargo-zigbuild 0.24.0 for the static musl `nestlet-agent` and `nestlet-oci-prepare` (the rig's build, with the checkout, scratch and cargo paths remapped); `control/init.c` and `process.c` built with `zig cc`; the builder image `catthehacker/ubuntu@sha256:a17ca1ab…eaa9` for the kernel, `gzip` and `mke2fs`. The initramfs is one sorted newc archive (`init`, `process`, `agent`, `nestlet-oci-prepare`, `dev`, `sys`, `etc`, root-owned, fixed mtimes, `gzip -n`); `boot.qcow2` is an empty 16 MiB qcow2; `blank.qcow2` is an empty 128 MiB ext4 with a fixed UUID, hash seed and creation time. The builder image also installs `flex`, `bison`, `bc`, `libelf-dev`, `cpio`, `lz4` and `qemu-utils` with apt, which are not pinned: `lz4` compresses the x86-64 kernel and `qemu-img` decides the qcow2 layout, so another version of either could change a digest; `tool-versions.txt` records what was used.

`.github/workflows/guest-assets.yml` runs `guest:build` and `guest:check` on pull requests that touch these inputs and on manual dispatch (the files are uploaded as workflow artifacts), and on a pushed tag `v*` attaches the five x86-64 files and `SHA256SUMS` to that tag's release, creating it when missing. The release notes carry a changelog: the `feat`, `fix`, `perf` and breaking (`!`) titles of the pull requests merged since the previous release, so write those titles for users; a stable version compares with the previous stable one. Only that job has `contents: write`. CI takes the kernel from the cache of `main`, keyed by `scripts/guest/build.ts`, `container.ts` and `kernel.ts`, and `guest:check` still compares it with the pinned digest. A pull request never compiles the kernel: one that changes those files skips the guest jobs with a warning, and `main` compiles it and compares the digests after the merge, so check that run before tagging. A run on Mondays and Thursdays compiles it from source. A local `guest:build` always compiles it.

Release procedure: `bun run release:prepare host <version>` (bumps the `version` of every crate in `crates/` and the `=` pins between them, `Cargo.lock`, and `guest-assets.json`'s `version`, refusing a version that is not greater; then runs `guest:build`, `guest:pin` and `guest:check`; needs Docker) → optionally `bun run release:binaries` (see below) → pull request (CI rebuilds and compares) → merge → tag `v<version>` on the merge commit → the workflow publishes. The tag must equal `v` plus the `nestlet-runtime` version; the workflow fails otherwise. A change of the agent, the preparation helper, the fixtures or the toolchain changes the digests: the pull request must carry the new `guest-assets.json`, and the files of an already published version are never replaced (the next release gets the next version). The integration tests of `nestlet daemon install` replace the manifest with `NESTLET_TEST_GUEST_MANIFEST`, which debug builds read and release builds ignore.

SDK releases: `bun run release:prepare sdk <version>` (bumps `sdks/typescript/package.json`, `sdks/python/pyproject.toml` and their locks, and pins the engine; it needs uv and a host release that carries `nestlet-ffi-<version>-x86_64-linux.so`) → pull request → merge → run the `sdk-release` workflow from `main` with that version (`gh workflow run sdk-release.yml -f version=<version> -f dry-run=false`; after tagging it also creates the GitHub release `Nestlet SDK <version>` on `sdks/typescript/v<version>`, with the changelog of `scripts/release/changelog.sh` and never marked latest, because the installers follow `releases/latest`; the default `dry-run=true` verifies and packs only, and also works on a version already released, warning and packing with `npm pack` because npm refuses even a dry-run publish of it). The workflow refuses a version that differs from the package or, for a real release, is already on npm, on PyPI or tagged, runs the gates of the three SDKs, publishes `nestlet` to PyPI and then to npm through trusted publishing (OIDC, no stored token; npm attaches provenance), tags `sdks/typescript/v<version>`, `sdks/go/v<version>` and `sdks/python/v<version>` on that commit and waits until npm and PyPI serve the version and the Go module resolves from its tag (all must hold, or the run fails), then up to 10 minutes for the public Go proxy, which can answer 404 for about an hour after a tag; when it does the run still succeeds, with a warning that names the `go list` command to check later. A run that fails after publishing to one registry creates no tag and names what is already public; publish a new version to recover. The three SDKs share the version. npm must trust the workflow once: on npmjs.com, package `nestlet` → Settings → Trusted publisher → GitHub Actions, owner `tinfra-dev`, repository `nestlet`, workflow `sdk-release.yml`. PyPI needs the same values once, before the first release: on pypi.org, Publishing → Add a pending publisher, project `nestlet`. Whoever can run workflows on `main` can publish.

## Branch builds

`.github/workflows/branch-build.yml` builds `nestlet` and `nestletd` for each push that changes them, on any branch of this repository, and signs the archive for that branch and commit. It creates no tag and no release. The archive is a workflow artifact kept 30 days; `gh workflow run branch-build.yml --ref BRANCH` makes a new one. `nestlet update --branch BRANCH` installs it (see [Updating](../runtime/README.md#updating)).

The archive is the one of `bun run release:binaries --branch BRANCH --commit SHA`, whose programs print `<version>+<commit>`. The run finishes without an archive, with a warning that gives the reason, when `guest-assets.json` differs from the one of the published version or that version has no tag yet: the daemon could not download its guest files.

## Release binaries and installer

`cd scripts && bun run release:binaries` builds `nestlet` and `nestletd` for `x86_64-unknown-linux-musl` (static and stripped; Rust 1.99.1, zig 0.14.1 and cargo-zigbuild 0.24.0 as for the guest agent; `--locked`; checkout, scratch and cargo paths remapped) and writes `dist/release/<version>/nestlet-<version>-x86_64-linux-musl.tar.gz` (`bin/nestlet`, `bin/nestletd`, `README`; sorted names, root owner, fixed mtime, `gzip -n`) and `nestlet-<version>-x86_64-linux-musl.tar.gz.sha256`. Two builds give identical tarballs; compare them with `cmp` after building with different `--out` and `--work` directories. The binaries embed `guest-assets.json`, so run `guest:pin` first.

The macOS archive, `nestlet-<version>-aarch64-macos.tar.gz`, is made in two steps. On an Apple Silicon Mac, `bun run release:macos-programs` builds and signs ad hoc `nestlet`, `nestletd`, `nestlet-net`, `nestlet-vz-helper` and `mke2fs` for macOS 13 (Rust 1.99.1, Go, Swift and Xcode's tools). `bun run release:macos-archive` then packs them on Linux with the ARM64 guest files and the notices. In CI they are the jobs `macos-programs`, `guest-arm64` and `macos-archive` of `guest-assets.yml`; a tag attaches the archive and its `.sha256` with build provenance.

`install/install.sh` (POSIX `sh`) is what the release publishes as `install.sh`: it refuses anything but Linux x86-64 and Apple Silicon macOS, downloads the tarball and its `.sha256` for `NESTLET_VERSION` (default: the release `/releases/latest` points to), installs nothing unless the digest matches, copies both binaries into `${NESTLET_INSTALL_DIR:-$HOME/.local/bin}` and warns when that directory is not on `PATH`. On macOS it unpacks the archive in `${XDG_DATA_HOME:-~/.local/share}/nestlet/versions/<version>/` and links both binaries instead. `NESTLET_DOWNLOAD_BASE` (with `NESTLET_VERSION`) replaces the release URL for tests: serve `dist/release/<version>/` with any static HTTP server and install into a temporary directory.

The Windows archive, `nestlet-<version>-x86_64-windows.zip`, is built on Linux. `bun scripts/engine/windows.ts dist/windows/third-party` builds QEMU, `qemu-img` and `mke2fs` for Windows in an Alpine image pinned by digest and caches their source archives in `dist/windows/sources` (needs Docker and curl). `cd scripts && bun run release:windows-archive` then builds `nestlet`, `nestletd`, `nestlet-signin` and `nestlet-net` for Windows (Rust 1.99.1 with the `x86_64-pc-windows-gnu` target, zig, cargo-zigbuild, Go and Python 3), adds the x86-64 guest of `guest:build` and writes into `dist/windows/<version>/` the zip, `nestlet-<version>-x86_64-windows-sources.tar` (with the sources of the kernel and qboot) and a `.sha256` of each. In CI this is the job `windows-archive` of `guest-assets.yml`, and `windows-install` installs its result on Windows. A tag attaches the zip, the sources, their `.sha256` and `install.ps1` with build provenance.

`install/install.ps1` (Windows PowerShell 5.1) refuses anything but Windows x86-64, downloads the zip and its `.sha256` for `NESTLET_VERSION` (default: the release `/releases/latest` points to), installs nothing unless the digest matches, unpacks into `%LOCALAPPDATA%\nestlet\versions\<version>\`, points the junction `%LOCALAPPDATA%\nestlet\bin` at it, adds that to the user's `PATH` and stops a running host before an update. `NESTLET_DOWNLOAD_BASE` replaces the release URL for tests, as for `install.sh`. To test it on Windows, run `bun test test/install-windows.test.ts` in `scripts/` from Windows PowerShell, not PowerShell 7, whose modules hide those of 5.1. The tests use stand-in programs, change your user `PATH` and put it back. The `windows-installer` job runs them on pull requests.

On a tag `v*` the workflow's `release` job attaches the five guest assets, their `SHA256SUMS`, the tarball, its `.sha256`, `install.sh` and the files of [the engine](#the-engine); pull requests that touch the binaries' inputs build the tarball as an artifact only. Before uploading, the job records SLSA build provenance for the guest assets, the tarball and `install.sh` (`actions/attest-build-provenance`, signed through Sigstore); anyone can check a downloaded file with `gh attestation verify FILE --repo tinfra-dev/nestlet`. Releases up to v0.2.3 have no attestations, and those up to v0.7.9 are signed as `Luqueee/nestlet`, the owner before the repository moved.

## The engine

The engine supplies the native addon, QEMU, helpers, OVMF firmware and guest assets for embedded SDK execution. Its manifest identifies the files; SDK release metadata pins the manifest and native artifact. It also includes the standalone `nestletd` for external-host use, plus `NOTICE` and `SOURCES.txt`.

- `bun scripts/engine/build.ts OUT SOURCES` builds the third-party programs in an Alpine image pinned by digest, from the source archives pinned by SHA-256 in `scripts/engine/versions.env` (needs Docker; about 15 minutes).
- `cd scripts && bun run engine:pack --third-party OUT --sources SOURCES` writes `dist/engine/<version>/nestlet-engine-<version>-x86_64-linux.tar.gz`, `nestlet-engine-<version>-sources.tar` (the source archives, which the GPL programs require, among them that of qboot) and their `.sha256`. It needs `release:binaries` and `guest:build` to have run for the same version.
- The `third-party` and `engine` jobs of `guest-assets.yml` do this on a tag or a manual run: the programs and the Node addon build in parallel with the guest assets, and `engine` packs them and checks that the programs are static and that QEMU has the devices the host uses; a tag attaches the files to the release with build provenance.
- The same workflow builds the C library for the Python SDK, `nestlet-ffi-<version>-x86_64-linux.so`, against glibc 2.28, and a tag attaches it with its `.sha256` and build provenance.
- npm: `gh workflow run engine-package.yml -f version=<host version> -f dry-run=false` publishes `@nestlet/engine-linux-x64` from that release (npm must trust the repository for the package). SDK release preparation verifies the attested engine, pins the TypeScript package, embeds the engine and static library in the Go module and pins the engine and C library of the Python package. Go applications do not download an engine at runtime. Order: host release, `engine-package`, `release:prepare sdk`, review and merge, `sdk-release`.
- PyPI: `bun scripts/engine/embed-python.ts WHEEL ENGINE_TAR_GZ LIBRARY OUT` makes the Linux wheel of a release from the plain one and checks both; the `sdk-release` workflow runs it. For a local engine in the source tree, use `bun scripts/engine/embed-python.ts --dev ENGINE_DIR LIBRARY`. It rewrites `sdks/python/src/nestlet/_engine_pin.py`; do not commit that change.
- Real checks: use `--host embedded` in TypeScript or `--host engine` in Go and Python with `NESTLET_OCI_ARCHIVE`; each uses the SDK's zero-argument client and an isolated `PATH` and XDG directories.

### Adding an SDK

Generate wire messages and service definitions from [`api/nestlet/machines/v1`](../../api/nestlet/machines/v1), and reuse the canonical error reasons and conformance operations rather than maintaining a second protocol. The public builders, lifecycle and error types should follow the target language's conventions. The existing generation entry points are `npm run generate` in `sdks/typescript` and `make generate` in `sdks/go` and `sdks/python`.

Use the versioned C interface in [`nestlet.h`](../../crates/nestlet-ffi/include/nestlet.h); the Node adapter, the Go cgo adapter and the Python `ctypes` module (`sdks/python/src/nestlet/_native.py`) are examples. Open a runtime with the packaged manifest, its pinned digest and matching version. Pass protobuf messages to calls using canonical method names. Poll the borrowed readiness descriptors without reading or closing them, handle backpressure and terminal status, and free returned buffers and handles as specified by the header. Close and cancel without blocking an event loop or racing a handle's destruction. System-disk import borrows a read-only descriptor only until the call starts.

Package the matching native library and engine with the SDK: do not download them on first use or silently switch to a host. Verify the manifest, version, architecture and artifacts before execution; retain the engine's notices and source distribution. Follow the [shared conformance instructions](../../api/conformance/README.md), run both external and embedded modes where applicable, and test cleanup and process death with KVM. Supply `NESTLET_TEST_SYSTEM_DISK` to exercise system-disk import, snapshot and fork.

## Documentation site and discoverability

The user documentation is published at <https://luqueee.dev/docs/nestlet/> from `content/docs/nestlet/` in the [portfolio repository](https://github.com/Luqueee/portfolio). [discoverability.md](discoverability.md) covers the Context7 configuration and how to check whether AI assistants find Nestlet and use it correctly.

## Versioning

Two version lines, both [SemVer](https://semver.org) and still in 0.x:

| Line | What carries it | Released as |
| --- | --- | --- |
| Host | every crate in `crates/` (one version, `=` pins between them), the `nestlet` CLI, `nestletd` and the guest assets (`guest/<version>/`, bound to the host that verifies them) | tag `v<version>`: GitHub release with binaries and `install.sh` |
| SDK | the TypeScript package `nestlet`, the Go module `sdks/go` and the Python package `nestlet`, always at the same version (`sdks/typescript/package.json`, `sdks/python/pyproject.toml`) | `sdk-release` workflow: npm, PyPI, tags `sdks/typescript/v<version>`, `sdks/go/v<version>` and `sdks/python/v<version>` |

The lines are independent: a host fix does not release the SDKs and the reverse. What binds them is the gRPC API, versioned by package name (`nestlet.machines.v1`), and the capabilities the host reports.

- **While in 0.x** a minor bump (0.4.x → 0.5.0) marks an incompatible change, a patch bump everything else, additions included; `^0.4.1` in npm and Cargo accepts 0.4.x only.
- **Development versions of the host** are `X.Y.Z-dev.N`, with N from 1, and come before `X.Y.Z`. They follow the release procedure above: `bun run release:prepare host 0.7.1-dev.1`, pull request, merge and the tag `v0.7.1-dev.1`. The files are signed like any other, and GitHub marks the release as a prerelease, so `install.sh` and `install.ps1` only install it with `NESTLET_VERSION=0.7.1-dev.1`. They are not published to npm, and `release:prepare sdk` refuses to run until the final version replaces them.
- **Incompatible for the host:** removing or changing a CLI command, flag or output that scripts read, a `host.json` field, or a behaviour callers rely on. **For the SDKs:** any change to the exported TypeScript, Go or Python API other than an addition; `bun run release:check-sdk <version>` compares the three against the last SDK release, and `release:prepare sdk` and the `sdk-release` workflow refuse a version too small for the changes found.
- **The API** changes only compatibly inside `v1` (new fields and methods; never a removed or renumbered field), enforced by `buf breaking` in `check:api`. An incompatible API would be a new `nestlet.machines.v2`, served next to `v1` while SDKs need it.
- **1.0** is a decision of the owner, once the SDK API and the CLI are declared stable; Go's `/v2` module path rule applies from 2.0.

Compatibility, checked by running the fake-host conformance of the TypeScript and Go SDKs against the published host binaries:

| SDK | Host |
| --- | --- |
| 0.4.0, 0.4.1 | 0.2.0 – 0.2.3 (the API is unchanged across them; 0.2.0 is the first release with binaries) |

## Real-VM verification

`cd scripts && bun run test:image-storage [IMAGE...]` measures the peak and kept disk space and the start time of machines created from images, with a private host. It needs KVM and network access, and `cargo build -p nestlet-runtime --bins` first.

`.github/workflows/real-vm.yml` and `cd scripts && bun run test:vm` run the opt-in QEMU/KVM tests that the checks above never boot. Neither runs on pull requests. **No self-hosted runner is registered for this repository**, so a dispatch currently queues without running; a queued, cancelled or absent run is not verification. The one recorded run of this entry point was made by hand on a developer machine, not on a runner (see [Recorded runs](#recorded-runs)).

The conformance scenarios of the SDKs against a real host, run in parallel on this machine and on others reachable over SSH, are covered separately in [nestlet-rig](rig.md).

### What it runs

The script runs five cases one after another, each with its own timeout (`NESTLET_REAL_VM_CASE_TIMEOUT`, default 480 s; the test build is bounded by `NESTLET_REAL_VM_BUILD_TIMEOUT`, default 1200 s). Every case uses `--ignored --exact` with `--locked --offline`:

| Case | Command (test binary, test) | Fixture inputs |
| --- | --- | --- |
| `readiness` | `conformance guest_ready_and_owned_cleanup` | `NESTLET_QEMU_SMOKE_FIXTURE` |
| `legacy-control` | `conformance legacy_guest_control_rejected` | `NESTLET_LEGACY_CONTROL_FIXTURE` as `NESTLET_CONTROL_SMOKE_FIXTURE` |
| `guest-conformance` | `bash crates/nestlet-runtime/tests/fixtures/control/test-default-dns.sh guest_conformance` (private user, network and mount namespaces) | `NESTLET_NETWORK_FIXTURE` as `NESTLET_CONTROL_SMOKE_FIXTURE`, `NESTLET_NETWORK_HELPER`, `NESTLET_OCI_HELPER` |
| `native_cli` | `host_grpc real_qemu::cli::real_qemu_native_cli` | `NESTLET_CONTROL_SMOKE_FIXTURE`, `NESTLET_OCI_HELPER`, `NESTLET_FOREGROUND_AGENT`, `NESTLET_CLI_SMOKE_SHELL` |
| `guest_statistics` | `host_grpc real_qemu::cli::real_qemu_guest_statistics` | the same inputs |

`guest_conformance` is the aggregate suite: guest control and process execution, workspace exec and disk, offline networking, default DNS and the DNS forwarder, local DNS/HTTP/HTTPS/proxy, forwarding collision and isolation, guest OCI preparation and the consumer API (11 cases). The script requires each of them to report `passed`. The Bun-only `bun_inspects_over_unix_socket` and the `nestlet-images` OCI-layout tests do not boot a VM and are not part of this path.

A case fails, and the run exits nonzero after running the remaining cases, if the test exits nonzero or times out, does not report exactly one passed test (a filter that matches nothing is a failure), prints any `| skipped` or `| failed` conformance row, or leaves anything in its private `TMPDIR` or a process whose command line names it. Leaked directories are listed in `<case>.leaked` and removed, leaked processes are killed; the private directory is removed on success, failure, `INT` and `TERM`. Missing prerequisites fail before any test runs, listing every problem. The tests' own `fixture checksum`, `/dev/kvm` and tool checks stay in force.

### Invocation

On the prepared runner, from a checkout of the revision under test:

```sh
export NESTLET_QEMU_SMOKE_FIXTURE=/opt/nestlet-real-vm/readiness
export NESTLET_CONTROL_SMOKE_FIXTURE=/opt/nestlet-real-vm/control
export NESTLET_NETWORK_FIXTURE=/opt/nestlet-real-vm/network-control
export NESTLET_LEGACY_CONTROL_FIXTURE=/opt/nestlet-real-vm/legacy-control
export NESTLET_NETWORK_HELPER=/opt/nestlet-real-vm/network-helper
export NESTLET_OCI_HELPER=/opt/nestlet-real-vm/nestlet-oci-prepare
export NESTLET_FOREGROUND_AGENT=/opt/nestlet-real-vm/nestlet-agent
export NESTLET_CLI_SMOKE_SHELL=/opt/nestlet-real-vm/busybox
NESTLET_REAL_VM_DIAGNOSTICS=/absolute/new/empty/dir cd scripts && bun run test:vm
```

The diagnostics directory (a fresh temporary one if unset; it must be empty) receives `environment.txt` (revision, host, QEMU versions, fixture manifest and helper digests), `build.log`, one `<case>.log` per case and `summary.txt` with the tested revision and each case's outcome.

### Prerequisites checked

Linux x86-64; a readable and writable `/dev/kvm`; `rustup` with Rust 1.99.1 and the locked dependencies already fetched (`cargo fetch --locked`; cases run `--offline`); protoc 36.2 (`PROTOC` or `PATH`; `bun run setup:ci protoc` installs it with a checked hash); `qemu-system-x86_64`, `qemu-img`, `passt` (the user-mode network), `git`, `sha256sum`, `unshare`, `mount`, `ip`, `timeout`, `pgrep`, `pkill`, `gcc` with static libc, `tar`, `jq`, `mkfs.ext4` and `debugfs`; and unprivileged user, network and mount namespaces (on Ubuntu 24.04 `kernel.apparmor_restrict_unprivileged_userns` must allow them). Each fixture directory must hold regular files `bzImage`, `initramfs.cpio.gz`, `base.qcow2` and a `SHA256SUMS` that verifies, with the kernel and base disk equal to the pinned hashes below. QEMU, `qemu-img` and the Go and OCI helper toolchains are not pinned; the versions in use are recorded in `environment.txt`.

### Fixture provenance and preparation

Prepare all inputs once, offline from this repository's revision, on a trusted build host (not the runner's job), then copy them to `/opt/nestlet-real-vm` owned by root and read-only to the job user. Each artifact below must be rebuilt, never downloaded as a binary.

| Input | Provenance and preparation | Pinned check |
| --- | --- | --- |
| `readiness` | [Readiness fixture](../../crates/nestlet-runtime/tests/fixtures/guest/README.md): Linux 6.12.63 tarball, signature and kernel.org key, built with `guest/build.sh`, whose `/init` is compiled in the pinned builder image and whose result must boot on the baseline `qemu64` CPU under TCG before the build succeeds (needs Docker and `qemu-system-x86_64` on the build host) | `bzImage` `08450c2a…cc4cba`, `base.qcow2` `a8689625…c15c` (checked by the script) |
| `control` | [Control fixture recipe](../../crates/nestlet-runtime/tests/fixtures/control/README.md), pinned builder image, Rust, protoc and cpio, on top of `readiness` | same kernel and disk; manifest verified. The initramfs changes with the agent source, so it is identified by the manifest digest in `environment.txt`, not a pin. Copy the `qboot.rom` of the guest assets into the directory: the CLI cases boot with it, and the script checks only that it is there |
| `network-control` | `control` plus the Go helper, via `control/build-network.sh` as documented there | same kernel and disk; manifest verified |
| `network-helper` | `network.go` built with the pinned `golang:1.26-bookworm` image (`sha256:dc40a13b…c98fc0`), the same file added to `network-control` | recorded in `environment.txt`; the Go build is not claimed reproducible |
| `nestlet-oci-prepare` | `RUSTFLAGS='-C target-feature=+crt-static' cargo build --locked --offline --release --target x86_64-unknown-linux-gnu -p nestlet-images --bin nestlet-oci-prepare` in the pinned build environment, see [the runtime guide](../runtime/README.md#build-and-verify-the-preparation-helper) | recorded in `environment.txt` |
| `nestlet-agent` | the static agent from the control recipe | SHA-256 `13d8b222…41cb`, checked by the script; a deliberate agent change must update this pin and `control/build.sh` together |
| `legacy-control` | pre-v3 control fixture: build the control recipe at commit `ac4cdd0200e802c010eefb6cbae6e204541b367e` (the parent of `0a794f6`, which introduced control v3) | initramfs `b0baa3f5…290e` (agent `5dc0556b…753a`), checked by the script. Rebuilt twice at that commit on 2026-12-13 with the control recipe, identical; the earlier pins (`13c0fb1a…d238`, agent `95d3cdaf…9acb`) did not reproduce, and the commit's own `control/build.sh` still carries the old agent pin, so that one line must be edited to the new agent hash to build it |
| `busybox` | trusted static BusyBox with the `sh`, `nslookup` and `wget` applets | applets checked by the script; digest recorded in `environment.txt`. No source or digest is pinned yet |

The full hashes are in the fixture READMEs and `scripts/test/vm.ts`. A matching checksum identifies bytes; it is not an audit of them. The script does not download fixtures, pull images or use mocks.

### Runner isolation and permissions

The tests create user, network and mount namespaces, listen on host ports 38191 and 38192, run guests that may reach host and LAN services (`--network`) and execute fixtures and helpers supplied by the operator. Use a dedicated, single-purpose, **ephemeral** (`--ephemeral`) Linux x86-64 runner VM or host with KVM, no credentials, no access to internal networks or other runners, and the fixtures baked into its image. Do not share it with other repositories or jobs, or reuse a persistent machine across runs: the script's cleanup is verification, not the isolation boundary. Register it with the labels `self-hosted`, `linux`, `x64` and `nestlet-real-vm`, in a runner group restricted to this repository **and** to the workflow `.github/workflows/real-vm.yml@refs/heads/main`.

The workflow is dispatched manually only, with no inputs, and requests `contents: read`. Its guards (`ref == refs/heads/main`, a protected branch, an ancestry check against `origin/main`, a GitHub-hosted job that must pass before the dedicated runner is used) live in the workflow file, which a branch can edit when dispatching it. The restriction of the runner group to the main-ref workflow, and an `environment` named `real-vm` limited to the `main` branch with required reviewers, are therefore mandatory operator settings; they cannot be checked from this repository. The job never checks out a pull request, uses `persist-credentials: false` and keeps diagnostics for 14 days as an artifact named `real-vm-diagnostics-<run>-<attempt>`. The job timeout is 100 minutes; the runner's cargo and Rust installations are fetched at run time, so the job needs access to crates.io, static.rust-lang.org and github.com for protoc.

### Recorded runs

| Date | Revision | Host | Result |
| --- | --- | --- | --- |
| 2026-12-13 | `a886009776791a8e44530ee1ce98a4d13f90b016` (head of the branch that fixed the entry point; the same tree was then merged) | Linux 7.3.8-1-cachyos x86-64 (AMD Ryzen 7 9700X), QEMU and qemu-img 11.1.4, `-cpu host`, unprivileged namespaces available | all seven cases passed: `readiness` 1 s, `legacy-control` 1 s, `guest-conformance` 51 s (11 cases), `host-grpc` 6 s, `foreground-attach` 8 s, `native_cli` 15 s, `guest_statistics` 3 s |
| 2026-12-13 | `3b321c0e9ce2f1cff016effb08611a7e8033fe64` (head of the macOS-agent branch, after the agent and control fixture were re-pinned) | same host and tools as above | all seven cases passed again: `readiness` 1 s, `legacy-control` 1 s, `guest-conformance` 47 s, `host-grpc` 6 s, `foreground-attach` 8 s, `native_cli` 13 s, `guest_statistics` 3 s; agent `13d8b222…41cb` and control initramfs `ae7da825…f17f4` rebuilt twice with the pinned recipe, identical; `network-control` rebuilt from it |
| 2026-12-13 | `f0d5cf53dc8144f0b73c23503c57b9f7e1472df6` (head of the macOS-lifecycle branch) | same host, tools and fixtures as the previous row | all seven cases passed: `readiness` 1 s, `legacy-control` 0 s, `guest-conformance` 48 s (the 11 Linux cases pass; the three `macos_*` cases are skipped naming `MacOsGuest`, the only skip the script accepts), `host-grpc` 6 s, `foreground-attach` 8 s, `native_cli` 14 s, `guest_statistics` 3 s |
| 2026-12-30 | `0634ae749a9aa4f357cb9944393eec2e3d9eeddf` plus the change to the CLI cases' inputs that this row came with | Linux 7.4.0-3-cachyos-eac x86-64, QEMU and qemu-img 11.2.0, `passt` of the 0.7.13 engine | all five cases passed: `readiness` 0 s, `legacy-control` 0 s, `guest-conformance` 30 s, `native_cli` 7 s, `guest_statistics` 1 s. A second run, with a QEMU wrapper that added `qboot.rom` to the direct boots without a firmware, passed too |

The kernel and agent of the last run were those of the 0.7.13 guest assets, given to the script through its `NESTLET_REAL_VM_PIN_*` variables. The pins in `scripts/test/vm.ts` and `control/build.sh` are still those of the runs of 2026-12-13, so they do not match the kernel and agent of current releases.

Fixtures used for the first run: the readiness fixture of the readiness-fixture recipe; `control` and the agent from the pinned recipe (agent `9c0ba163…e6e5`, built twice, identical); `network-control` with a Go helper built from `golang:1.26-bookworm` pulled by tag on that day (go1.26.12; the image ID named above is no longer pullable, so the helper bytes differ from the earlier build); `legacy-control` rebuilt at the documented commit (initramfs `b0baa3f5…290e`); BusyBox 1.35.0 static `x86_64-linux-musl` from busybox.net (SHA-256 `6e123e7f…1348`). The run found three defects, fixed in the same change: the `guest-conformance` case inherited `NESTLET_CLI_SMOKE_SHELL`, which changed the OCI fixture's default command; the CLI and foreground tests left read-only cache entries that the script's own cleanup could not remove; and the legacy fixture pin did not reproduce. It is one run on one machine: it does not make that machine a registered runner or show behavior on other hosts.

### Coverage and what is not claimed

When a run succeeds, `summary.txt` states the tested revision, the five cases above and their outcomes. It covers only Linux x86-64 with QEMU/KVM, the fixtures listed and `-cpu host` on that runner. It does not show behavior on other hosts, accelerators or guests, isolation or security guarantees, or the unpinned QEMU, Go and BusyBox contents. `scripts/test/vm.test.ts` checks the entry point's prerequisite, failure, skip, timeout and cleanup handling with simulated tools; it needs no KVM and is not real-VM coverage. Its `NESTLET_REAL_VM_KVM_DEVICE` and `NESTLET_REAL_VM_PIN_*` variables exist only for it: do not set them on the runner.
