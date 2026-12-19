#!/usr/bin/env bash
set -euo pipefail

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)
find_executable() {
  local path
  path=$(command -v -- "$1") || { echo "Missing executable: $1" >&2; exit 1; }
  printf '%s/%s\n' "$(cd -- "$(dirname -- "$path")" && pwd -P)" "$(basename -- "$path")"
}
arch=$(find_executable "${ARCH_LINT:-arch-lint}")
deny=$(find_executable "${CARGO_DENY:-cargo-deny}")
cargo=$(find_executable "${CARGO:-cargo}")
command -v jq >/dev/null || { echo 'Missing jq' >&2; exit 1; }
[[ $("$arch" --version) == 'arch-lint 0.12.0' ]] || { echo 'Expected arch-lint 0.12.0' >&2; exit 1; }
[[ $("$deny" --version) == 'cargo-deny 0.22.3' ]] || { echo 'Expected cargo-deny 0.22.3' >&2; exit 1; }
"$cargo" --version
printf '%s\n' 'arch-lint 0.12.0; cargo-deny 0.22.3'

tmp=$(mktemp -d "${TMPDIR:-/tmp}/nestlet-evaluation-XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
cp -R -- "$root/fixtures" "$tmp/fixtures"
mkdir "$tmp/cargo-home"
export CARGO_HOME="$tmp/cargo-home" CARGO_NET_OFFLINE=true CARGO_TARGET_DIR="$tmp/target"
unset CARGO
cargo_dir=$(dirname -- "$cargo")
export PATH="$cargo_dir:$PATH"

run() {
  local expected=$1; shift
  local status=0
  "$@" >"$tmp/stdout" 2>"$tmp/stderr" || status=$?
  if [[ $status != "$expected" ]]; then
    printf 'Unexpected exit %s (expected %s): ' "$status" "$expected" >&2
    printf '%q ' "$@" >&2; printf '\n' >&2
    cat "$tmp/stderr" >&2
    exit 1
  fi
}

while read -r name arch_exit deny_exit; do
  cd "$tmp/fixtures/$name"
  features=(); deny_features=()
  if [[ $name == feature_active ]]; then features=(--features alpha/extra); deny_features=(--all-features); fi
  run 0 "$cargo" metadata --format-version 1 --locked --offline "${features[@]}"
  jq -e --arg case "$name" '
    . as $m | [ .resolve.nodes[] as $n | $n.deps[] as $d | $d.dep_kinds[] |
      {from: ([$m.packages[] | select(.id == $n.id) | .name][0]),
       to: ([$m.packages[] | select(.id == $d.pkg) | .name][0]),
       rename: $d.name, kind: .kind, target: .target} ] as $edges |
    ({forbidden:["alpha","beta","beta",null,null], alias:["alpha","beta","renamed",null,null],
      dev:["alpha","beta","beta","dev",null], build:["alpha","beta","beta","build",null],
      cfg_windows:["alpha","beta","beta",null,"cfg(windows)"],
      feature_active:["alpha","beta","beta",null,null], unregistered:["alpha","gamma","gamma",null,null]}[$case]) as $expected |
    if $case == "feature_inactive" then ([ $edges[] | select(.from == "alpha" and .to == "beta") ] | length == 0)
    elif $expected != null then any($edges[]; [.from,.to,.rename,.kind,.target] == $expected)
    else true end' "$tmp/stdout" >/dev/null || { echo "$name: unexpected Cargo edges" >&2; exit 1; }
  run "$arch_exit" "$arch" check . --format json
  if [[ $arch_exit == 2 ]]; then
    if [[ $name == unknown ]]; then grep -q 'unknown scope' "$tmp/stderr"; else grep -q 'Failed to parse config' "$tmp/stderr"; fi
  else
    jq -e --argjson violation "$arch_exit" '
      (.violations | length > 0) == ($violation == 1) and
      (if $violation == 1 then .violations[0] | .code == "ALD001" and .rule == "no-beta-from-alpha" and .location.file == "alpha/src/lib.rs" else true end)' "$tmp/stdout" >/dev/null
  fi
  [[ $name != forbidden ]] || cp "$tmp/stdout" "$tmp/arch-repeat"
  run "$deny_exit" "$deny" deny --offline --format json "${deny_features[@]}" check bans
  if [[ $deny_exit == 2 ]]; then jq -se 'any(.[]; .fields.code == "banned")' "$tmp/stderr" >/dev/null; else jq -e . "$tmp/stderr" >/dev/null; fi
  [[ $name != forbidden ]] || cp "$tmp/stderr" "$tmp/deny-repeat"
  printf '%-17s arch=%s deny=%s\n' "$name" "$arch_exit" "$deny_exit"
done <<'CASES'
allowed 0 0
forbidden 1 2
unused 0 2
alias 0 2
dev 1 2
build 0 2
cfg_windows 1 2
feature_active 1 2
feature_inactive 1 2
unknown 2 2
stale 0 2
malformed 2 2
suppress 0 2
suppress_stale 0 2
unregistered 0 2
CASES

for pair in deny_malformed:1 deny_unknown:0 deny_wrappers:0; do
  name=${pair%:*}; code=${pair#*:}
  cd "$tmp/fixtures/$name"
  run "$code" "$deny" deny --offline --format json check bans
  jq -s -e --argjson code "$code" 'if $code == 1 then any(.[]; .fields.message != null) else true end' "$tmp/stderr" >/dev/null
  printf '%-17s deny=%s\n' "$name" "$code"
done
cd "$tmp/fixtures/forbidden"
run 1 "$arch" check . --format json
cmp -s "$tmp/stdout" "$tmp/arch-repeat" || { echo 'arch repeat differs' >&2; exit 1; }
run 2 "$deny" deny --offline --format json check bans
cmp -s "$tmp/stderr" "$tmp/deny-repeat" || { echo 'deny repeat differs' >&2; exit 1; }

mkdir "$tmp/intercept"
cat >"$tmp/intercept/cargo" <<'SH'
#!/bin/sh
printf '%s\n' "$*" >> "$CARGO_INTERCEPT_LOG"
case "$1" in
  fetch) exit 0 ;;
  metadata) echo 'fixture: cargo metadata deliberately unavailable' >&2; exit 127 ;;
  *) exit 127 ;;
esac
SH
chmod +x "$tmp/intercept/cargo"
export CARGO_INTERCEPT_LOG="$tmp/calls" PATH="$tmp/intercept:$PATH"
run 1 "$deny" deny --offline --format json check bans
grep -q '^fetch ' "$tmp/calls"
grep -q '^metadata ' "$tmp/calls"
jq -se 'any(.[]; (.fields | tostring | contains("metadata") and contains("deliberately unavailable"))) and (any(.[]; .fields.code == "banned") | not)' "$tmp/stderr" >/dev/null
printf '%s\n' 'repeat diagnostics: identical; injected metadata failure: error (exit 1)' 'All evaluation assertions passed.'
