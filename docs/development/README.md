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

## Architecture policy

Register each new workspace package in `architecture-policy.json` with its classification and accountable owner. An owner is a role, not proof of human review.

The evaluation in [the tool evaluation](../../tool-evaluation/README.md) found that neither arch-lint nor cargo-deny demonstrated the directed, kind-specific workspace policy and registration checks. The existing inventory tool therefore checks only those gaps using locked Cargo metadata; cargo-deny remains responsible for the separate external dependency bans policy. No additional generic linter is selected.

`architecture-policy.json` is a strict version 1 object with `version`, `packages`, `allow` and `exceptions`. Each package has exactly `name` (the unique Cargo package name), `classification` and `owner`. Each allow has exactly `from`, `to`, `kind` (`normal`, `dev` or `build`) and `target`: `null` for an unconditional dependency or the exact target condition string reported by Cargo metadata, such as `"cfg(windows)"`. For example, `{"from":"alpha","to":"beta","kind":"normal","target":"cfg(windows)"}` permits only that particular edge, not an unconditional or Unix edge. Relationships are directed and absent permissions are denied. Each exception has exactly `rule` (`ARCH-DENIED-EDGE`), `from`, `to`, `kind`, `target`, `owner`, `reason`, and `expires` (Gregorian `YYYY-MM-DD`, valid through that UTC date). Empty text, wildcards, unknown fields, duplicates, unknown references and conflicting permissions are rejected. Unused permissions and exceptions are violations in the analyzed configuration. An exact current exception produces a pending-human-review warning; it is not approval. Integration requires verifiable human approval through a configured review platform; none exists, so exceptions are not authorized for integration.

The checker runs `cargo metadata --format-version 1 --locked` with default features and no platform filter. It examines resolved direct dependencies between workspace package identities, including renamed dependencies and the reported normal/dev/build kinds and target conditions without a target filter. Target conditions are compared as exact metadata strings, not evaluated for logical equivalence. It does not evaluate inactive optional dependencies, feature combinations other than the default, declarations absent from Cargo's resolution, external dependency policy, source semantics, build-script or proc-macro behavior. It does not offer feature or target selection; permissions needed only outside this configuration appear stale. It requires Cargo, locked dependencies and, when exceptions exist, a correct system UTC clock. Missing or invalid inputs are analysis errors, not passes.

JSON output is a versioned object with `format_version: 1`, `outcome` (`success`, `violation`, `analysis_error`), `context` and `findings`. Each finding contains `rule`, `severity`, `subject`, `message`, `remediation` and `context`; the human rendering uses the same fields. Findings are sorted by rule then serialized subject. Exit statuses are 0 for success (including pending-review warnings), 1 for policy violations, and 2 for analysis errors. Rule identifiers and this schema are the machine contract; changes require an explicit compatibility decision.

These commands exercise the local host and default feature selection only; they do not establish a supported platform matrix, portability, isolation or runtime behavior. The initial local environment is Linux. `--all-targets` refers to Cargo target types, not all platform triples. Missing tools, metadata, or locked dependencies are failures, not passes.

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

The required verification sequence uses Bash, jq, rustup with Rust 1.99.1 and its rustfmt and clippy components, cargo-deny 0.22.3, and OpenSpec CLI 2.3.0. Install the pinned cargo-deny as above. Install OpenSpec in a separate directory with Node.js >= 22.20.0 and npm (network required):

```sh
TOOLS="$(mktemp -d)"
npm install --prefix "$TOOLS" --save-exact @fission-ai/openspec@2.3.0
export PATH="$TOOLS/node_modules/.bin:$PATH"
openspec --version  # must print 2.3.0
```

Keep the cargo-deny installation's `bin` directory on `PATH` too. This pins the CLI release, not its complete npm transitive dependency graph or binary provenance. Install the TypeScript client's locked dependencies with Node 24 and npm, then run from the repository root:

```sh
npm --prefix packages/client ci --ignore-scripts
bash scripts/test-verify.sh && bash scripts/verify.sh local
```

The first command tests the verification runner in an isolated temporary directory using simulated tools; it is not evidence that real tools ran. The second runs real formatting, locked compilation, Clippy, workspace tests (including architecture fixtures), dependency bans, `openspec validate --all --strict --no-interactive`, and the real architecture checker in JSON mode. It checks pinned versions and fails on missing prerequisites, failures or interruption. The checker may locally succeed with a visible pending-review warning; this is not approval. OpenSpec validation checks artifact validity, not implementation conformance. The supported analysis scope and exclusions are described above. These commands do not run the ignored real-VM smoke or verify isolation, license, advisory, other platforms or other feature configurations.

The TypeScript client gate also runs its build, unit tests, Oxfmt, type-aware Oxlint and package architecture checker. The lint and format rules match Luqu's OXC configuration, with paths adapted for generated code and the client's test files. The client checker validates its explicit import allowlist and public declaration surface separately from the Cargo policy.

For a future integration job, run both required commands with `integration` instead of `local`:

```sh
bash scripts/test-verify.sh && bash scripts/verify.sh integration
```

Integration mode always exits nonzero after the automated checks, even with no exceptions: no review platform or verifiable human approval is available. A pending exception is also reported. When a platform exists, an authorized human must configure required checks and actual review enforcement with verifiable approval evidence; local files, environment variables, bots and test fixtures cannot supply that evidence. The job must preserve tool versions and diagnostics, require successful completion of both commands and review enforcement, and treat missing, skipped, cancelled or interrupted required checks as non-success, not as optional or passed. Report the host and feature scope and explicitly identify unexercised platforms and configurations. `.github/workflows/verify.yml` keeps pull requests fast: three parallel jobs run formatting, Clippy and the workspace tests (`rust`), the TypeScript client gate (`client`), the client against the real `nestlet-host` with no VM (`client-real`, which sets `NESTLET_HOST_BIN` and `NESTLET_REQUIRE_REAL_HOST=1` so a missing binary fails instead of skipping) and OpenSpec validation (`openspec`). The full contract above (`test-verify.sh`, `verify.sh local`, which also builds the host for that suite, so also `cargo check`, dependency bans and the real architecture checker) runs on pushes to `main` and manually, and is the only run that saves the build cache; pull requests only restore it. `scripts/ci-tools.sh` installs protoc, cargo-deny and OpenSpec at the pinned versions, checking the SHA-256 of downloaded release assets. A green pull request therefore does not cover dependency bans or the architecture checker; a green run of either kind means the checks passed on a GitHub-hosted Linux runner, is not human review and does not run the opt-in QEMU tests. No branch protection, required-check rule or review integration is configured, so nothing blocks a merge on a red run.
