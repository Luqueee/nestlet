#!/usr/bin/env bash
set -Eeuo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/project/scripts" "$tmp/bin"
cp "$root/scripts/verify.sh" "$tmp/project/scripts/verify.sh"
for tool in bash dirname env jq grep mv rm cmp; do ln -s "$(command -v "$tool")" "$tmp/bin/$tool"; done
cat >"$tmp/bin/rustup" <<'STUB'
#!/usr/bin/env bash
printf '%s\n' "$*" >>"$LOG"
if [[ $* == 'run 1.99.1 rustc --version' ]]; then echo 'rustc 1.99.1 (fixture)'; exit; fi
if [[ ${FAIL_CHECK:-} == yes && $* == *'cargo check '* ]]; then exit 7; fi
if [[ $* == *'cargo run '* ]]; then
  case ${ARCH_CASE:-} in
    violation) echo '{"format_version":1,"outcome":"violation","findings":[{"rule":"ARCH-DENIED-EDGE","severity":"error"}]}'; exit 1 ;;
    error) echo '{"format_version":1,"outcome":"analysis_error","findings":[{"rule":"ARCH-ANALYSIS-ERROR","severity":"error"}]}'; exit 2 ;;
    invalid) echo 'not-json'; exit 0 ;;
  esac
  if [[ ${PENDING:-} == yes ]]; then
    echo '{"format_version":1,"outcome":"success","findings":[{"rule":"ARCH-EXCEPTION-PENDING-REVIEW","severity":"warning"}]}'
  else
    echo '{"format_version":1,"outcome":"success","findings":[]}'
  fi
fi
STUB
cat >"$tmp/bin/cargo-deny" <<'STUB'
#!/usr/bin/env bash
printf 'cargo-deny %s\n' "$*" >>"$LOG"
if [[ $1 == --version ]]; then echo 'cargo-deny 0.22.3'; fi
STUB
cat >"$tmp/bin/openspec" <<'STUB'
#!/usr/bin/env bash
printf 'openspec %s\n' "$*" >>"$LOG"
if [[ $1 == --version ]]; then echo 2.3.0; fi
STUB
cat >"$tmp/bin/npm" <<'STUB'
#!/usr/bin/env bash
printf 'npm %s\n' "$*" >>"$LOG"
if [[ ${FAIL_TYPESCRIPT:-} == yes ]]; then exit 8; fi
STUB
cat >"$tmp/bin/make" <<'STUB'
#!/usr/bin/env bash
printf 'make %s\n' "$*" >>"$LOG"
if [[ ${FAIL_GO:-} == yes ]]; then exit 9; fi
STUB
printf '#!/usr/bin/env bash\nexit 0\n' >"$tmp/bin/go"
cat >"$tmp/bin/cargo" <<'STUB'
#!/usr/bin/env bash
printf '<%s>\n' "$@" >"$RIG_ARGS"
exit "${RIG_STATUS:-0}"
STUB
chmod +x "$tmp/bin/rustup" "$tmp/bin/cargo-deny" "$tmp/bin/openspec" "$tmp/bin/npm" "$tmp/bin/make" "$tmp/bin/go" "$tmp/bin/cargo"
ln -s cargo "$tmp/bin/buf"
export PATH="$tmp/bin" LOG="$tmp/log" RIG_ARGS="$tmp/rig-args"
verify() { bash "$tmp/project/scripts/verify.sh" "$@" >"$tmp/output" 2>&1; }
for status in 0 1 2; do
  actual=0
  RIG_STATUS=$status verify real --only 'two words' --node vm || actual=$?
  [[ $actual == "$status" ]]
  printf '<%s>\n' run --release --locked -p nestlet-rig -- run --only 'two words' --node vm >"$tmp/expected"
  cmp "$tmp/expected" "$RIG_ARGS"
done
rm "$RIG_ARGS"
: >"$LOG"
verify local
grep -q 'Local checks completed' "$tmp/output"
[[ ! -e $RIG_ARGS ]]
if verify integration; then echo 'Integration without human review passed' >&2; exit 1; fi
grep -q 'Integration blocked: no review platform or verifiable human approval' "$tmp/output"
grep -q 'openspec validate --all --strict --no-interactive' "$LOG"
grep -q 'cargo run --locked -p workspace-inventory' "$LOG"
grep -q 'npm --prefix sdks/typescript run verify' "$LOG"
if FAIL_TYPESCRIPT=yes verify local; then echo 'Failed TypeScript gate passed' >&2; exit 1; else status=$?; fi
[[ $status == 8 ]]
grep -q 'TypeScript client checks' "$tmp/output"
grep -q 'make -C sdks/go verify' "$LOG"
if FAIL_GO=yes verify local; then echo 'Failed Go gate passed' >&2; exit 1; else status=$?; fi
[[ $status == 9 ]]
grep -q 'Go client checks' "$tmp/output"
if FAIL_CHECK=yes verify; then echo 'Failed check passed' >&2; exit 1; fi
grep -q 'Rust compilation' "$tmp/output"
for case_name in violation error invalid; do
  if ARCH_CASE=$case_name verify local; then echo "Architecture $case_name passed" >&2; exit 1; else status=$?; fi
  case $case_name in
    violation) [[ $status == 1 ]]; grep -q 'ARCH-DENIED-EDGE' "$tmp/output" ;;
    error) [[ $status == 2 ]]; grep -q 'ARCH-ANALYSIS-ERROR' "$tmp/output" ;;
    invalid) grep -q 'Invalid or unsuccessful architecture result' "$tmp/output" ;;
  esac
done
mv "$tmp/bin/cargo-deny" "$tmp/cargo-deny"
if verify; then echo 'Missing prerequisite passed' >&2; exit 1; fi
grep -q 'Missing prerequisite: cargo-deny' "$tmp/output"
mv "$tmp/cargo-deny" "$tmp/bin/cargo-deny"
mv "$tmp/bin/buf" "$tmp/buf"
if verify; then echo 'Missing Buf passed' >&2; exit 1; fi
grep -q 'Missing prerequisite: buf' "$tmp/output"
mv "$tmp/buf" "$tmp/bin/buf"
PENDING=yes verify local
grep -q 'human review' "$tmp/output"
if PENDING=yes verify integration; then echo 'Pending exception passed integration' >&2; exit 1; fi
grep -q 'approval is not verified' "$tmp/output"
if PENDING=yes APPROVED=yes verify integration; then echo 'Unverifiable approval passed integration' >&2; exit 1; fi
echo 'Verification regression fixtures passed (simulated tools only).'
