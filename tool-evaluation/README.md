# Architecture tool evaluation

This is an experiment, not the project's architecture policy or a tool selection. `fixtures/` contains the small local-path Cargo workspaces from the 2026-12-11 laboratory comparison; each is independently locked. The runner copies them into a newly created temporary directory, uses a separate temporary Cargo home and target directory, runs offline and removes only that directory. Nothing is installed or fetched by the runner. Bash, jq, a working Cargo/Rust toolchain and the two binaries below are prerequisites. Avoid tool-manager shims that install or update tools automatically; use real binary paths if necessary.

## Manual installation

Installation requires network access, a Rust toolchain compatible with both releases and the usual Cargo build prerequisites. Choose a **new, empty** directory for `TOOLS` and an already-installed Cargo executable. These commands install only into that directory, without using the global Cargo home or target directory:

```sh
export TOOLS="$(mktemp -d)"
export CARGO=/absolute/path/to/installed/cargo
CARGO_HOME="$TOOLS/cargo-home" CARGO_TARGET_DIR="$TOOLS/target" \
  "$CARGO" install --locked --root "$TOOLS" --version 0.12.0 arch-lint-cli
CARGO_HOME="$TOOLS/cargo-home" CARGO_TARGET_DIR="$TOOLS/target" \
  "$CARGO" install --locked --root "$TOOLS" --version 0.22.3 cargo-deny
```

Installation may need registry access; it is deliberately separate from the offline evaluation. Rust/Cargo 1.100.1 was used in the original comparison; versions and locked dependencies do not by themselves establish binary provenance or audited checksums.

From **any** working directory, with `REPO` set to the absolute path of this checkout:

```sh
export REPO=/absolute/path/to/nestlet
CARGO="$CARGO" ARCH_LINT="$TOOLS/bin/arch-lint" CARGO_DENY="$TOOLS/bin/cargo-deny" \
  bash "$REPO/tool-evaluation/run.sh"
```

Alternatively put `cargo`, `arch-lint` and `cargo-deny` on `PATH` and omit the variables. Variables can name executables on PATH or specify paths. The runner checks the exact analyzer versions, prints Cargo's version and fails on a missing tool, metadata error, unexpected exit, missing diagnostic, wrong graph edge or changed repeat output. It executes real `cargo metadata --format-version 1 --locked --offline`, `arch-lint check . --format json`, and `cargo-deny deny --offline --format json check bans`; feature_active additionally uses `--features alpha/extra` for metadata and `--all-features` for deny. It asserts representative JSON rule IDs, source location, and package/rename/kind/target edges, rather than treating an exit code as proof by itself. Captured output is temporary, not saved in the checkout.

## Observed results

On 2026-12-11 with Cargo 1.100.1, arch-lint 0.12.0 and cargo-deny 0.22.3, the runner asserted these exit codes (arch / deny):

| Fixture | Exits | Observation |
| --- | --- | --- |
| allowed | 0 / 0 | Separate permissive policies |
| forbidden | 1 / 2 | ALD001 source import / banned package |
| unused | 0 / 2 | Cargo dependency exists without a source import |
| alias | 0 / 2 | Source spelling `renamed` misses arch's `beta` pattern; Cargo resolves package `beta` |
| dev | 1 / 2 | Metadata records a dev edge |
| build | 0 / 2 | Metadata records a build edge; arch scope excludes `build.rs` |
| cfg_windows | 1 / 2 | Unfiltered metadata retains `cfg(windows)`; source scan is not target-aware |
| feature_active | 1 / 2 | Enabled optional edge present |
| feature_inactive | 1 / 2 | Optional edge absent from resolution; source scan still sees import; beta is itself a workspace member |
| unknown | 2 / 2 | Arch rejects an unknown **scope**, not an unknown Cargo package; deny's unrelated ban fires |
| stale | 0 / 2 | Arch does not flag the empty ghost scope; deny's unrelated ban fires |
| malformed | 2 / 2 | Invalid arch TOML rejected; deny config remains valid |
| suppress | 0 / 2 | Arch accepts the expired date as ordinary suppression reason; deny ban is unrelated |
| suppress_stale | 0 / 2 | Arch does not flag an unused suppression; deny ban is unrelated |
| unregistered | 0 / 2 | Cargo has gamma outside arch scopes; deny bans unrelated workspace member beta |

Additional deny-only probes: malformed deny TOML exits 1 with a JSON error log; a nonexistent `ghost` ban exits 0; beta banned with wrapper alpha exits 0. This single wrapper case does not prove a general directed allowlist. Deny's package ban applies globally to its graph/workspace membership, not specifically to the alpha → beta edge. In particular, beta membership explains its failure even when the optional edge is inactive. The five arch-specific unknown/stale/malformed/suppression cases do **not** evaluate equivalent deny policy features.

Arch findings use JSON `ALD001`, rule, severity and source location; config errors are text and exit 2. Deny emits JSONL on stderr, including `banned` diagnostics and summaries, and exits 2 for the observed ban or 1 for the malformed configuration. Neither output is the proposed versioned common findings contract. One additional identical forbidden run produced byte-identical arch stdout and deny stderr; this is not a universal determinism guarantee.

The failure-path probe puts an explicitly injected `cargo` executable first on PATH **only for that probe**. It logs invocations, pretends `fetch` succeeded without fetching, then fails `metadata` with a sentinel error. The real cargo-deny must call both, emit a JSON error containing the sentinel, exit 1 and not report a normal ban. The simulated fetch is only isolation of the metadata error, not evidence that fetching succeeded. All normal cases use real Cargo with an empty isolated Cargo home; there are no mocked graphs or successful analyzer results.

## Limits

The fixture policy is deliberately tool-specific: arch-lint scans matching source text, whereas cargo-deny bans package identities. Neither demonstrated the required directed, kind-specific workspace policy, registration and stale-entry checks, exception approval/expiry/non-use, or complete feature/target coverage. Metadata uses the default target resolution without `--filter-platform`, and the selected feature combinations only; no supported-platform matrix is claimed. No maintenance audit, security/advisory/license check, review-platform integration, runtime behavior or production policy was evaluated. Failures and missing tools are errors, never clean results.
