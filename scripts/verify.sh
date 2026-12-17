#!/usr/bin/env bash
set -Eeuo pipefail
cd "$(dirname "$0")/.."
mode=${1:-local}
if [[ $mode == real ]]; then
  shift
  exec cargo run --release --locked -p nestlet-rig -- run "$@"
fi
if [[ $# -gt 1 || ( $mode != local && $mode != integration ) ]]; then
  echo 'Usage: bash scripts/verify.sh [local|integration|real [RIG OPTIONS...]]' >&2; exit 2
fi
step=prerequisites
trap 'status=$?; echo "Verification incomplete or failed at: $step (exit $status)" >&2' ERR
trap 'echo "Verification interrupted at: $step" >&2; exit 130' INT
trap 'echo "Verification interrupted at: $step" >&2; exit 143' TERM
for tool in rustup cargo-deny openspec jq npm go buf; do
  command -v "$tool" >/dev/null || { echo "Missing prerequisite: $tool" >&2; exit 1; }
done
step='tool versions'
[[ $(rustup run 1.99.1 rustc --version) == 'rustc 1.99.1 '* ]] || { echo 'Rust 1.99.1 required' >&2; exit 1; }
[[ $(cargo-deny --version) == 'cargo-deny 0.22.3' ]] || { echo 'cargo-deny 0.22.3 required' >&2; exit 1; }
[[ $(openspec --version) == '2.3.0' ]] || { echo 'OpenSpec 2.3.0 required' >&2; exit 1; }
echo 'Tools: Rust 1.99.1; cargo-deny 0.22.3; OpenSpec 2.3.0'
run() { step=$1; shift; echo "==> $step"; "$@"; }
run 'Rust formatting' rustup run 1.99.1 cargo fmt --all -- --check
run 'Rust compilation' rustup run 1.99.1 cargo check --workspace --all-targets --locked
run 'Rust Clippy' rustup run 1.99.1 cargo clippy --workspace --all-targets --locked -- -D warnings
run 'Rust and architecture tests' rustup run 1.99.1 cargo test --workspace --locked
run 'dependency bans' env RUSTUP_TOOLCHAIN=1.99.1 cargo-deny deny --locked check bans
run 'nestlet-host build' rustup run 1.99.1 cargo build --workspace --bins --locked
run 'TypeScript client checks' env "NESTLET_HOST_BIN=$PWD/target/debug/nestlet-host" NESTLET_REQUIRE_REAL_HOST=1 npm --prefix sdks/typescript run verify
run 'Go client checks' env "NESTLET_HOST_BIN=$PWD/target/debug/nestlet-host" make -C sdks/go verify
run 'OpenSpec validation' openspec validate --all --strict --no-interactive
step='architecture policy'
echo "==> $step"
result=$(rustup run 1.99.1 cargo run --locked -p workspace-inventory -- --json Cargo.toml architecture-policy.json) || {
  status=$?
  printf '%s\n' "$result"
  echo "Verification incomplete or failed at: $step (exit $status)" >&2
  exit "$status"
}
printf '%s\n' "$result"
step='architecture result and pending review'
if ! jq -e '(.format_version == 1) and (.outcome == "success") and (.findings | type == "array") and all(.findings[]; (.rule | type == "string") and (.severity | type == "string"))' <<<"$result" >/dev/null; then
  echo 'Invalid or unsuccessful architecture result' >&2; exit 1
fi
if jq -e 'any(.findings[]; .rule == "ARCH-EXCEPTION-PENDING-REVIEW")' <<<"$result" >/dev/null; then
  echo 'Architecture exception requires actual human review; approval is not verified.' >&2
fi
if [[ $mode == integration ]]; then
  echo 'Integration blocked: no review platform or verifiable human approval is available.' >&2
  exit 1
else
  echo 'Local checks completed; human review and integration authorization are not verified.'
fi
