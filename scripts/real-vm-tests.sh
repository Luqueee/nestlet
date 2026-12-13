#!/usr/bin/env bash
# Real QEMU/KVM verification: runs the ignored real-guest cases and fails on any missing
# prerequisite, skip, timeout, failure or leaked resource. See docs/development/README.md.
# Usage: bash scripts/real-vm-tests.sh            (inputs are environment variables)
set -Eeuo pipefail
cd "$(dirname "$0")/.."
[[ $# == 0 ]] || { echo 'Usage: bash scripts/real-vm-tests.sh (see docs/development/README.md)' >&2; exit 2; }

toolchain=1.99.1
case_timeout=${NESTLET_REAL_VM_CASE_TIMEOUT:-480}
build_timeout=${NESTLET_REAL_VM_BUILD_TIMEOUT:-1200}
# Seams for scripts/test-real-vm-tests.sh; the workflow never sets them.
kvm=${NESTLET_REAL_VM_KVM_DEVICE:-/dev/kvm}
pin_kernel=${NESTLET_REAL_VM_PIN_KERNEL:-08450c2a4dfd0fb752ad917b56d0c49b9a7f5b3ee92a614e5d3b824009cc4cba}
pin_disk=${NESTLET_REAL_VM_PIN_DISK:-a868962514df6e6678042c72d4eebca7b842a2e4edd1df7e00bdf626a6fac15c}
pin_legacy=${NESTLET_REAL_VM_PIN_LEGACY_INITRAMFS:-b0baa3f5261caabe75cc73d9384ff946275b43cefeaa7094d53d73760c93290e}
# Same pin as control/build.sh: a changed agent source needs a deliberate update of both.
pin_agent=${NESTLET_REAL_VM_PIN_AGENT:-13d8b22258be05187701eb2995025bec63cf9d6cef6f712e7ab89aefc68941cb}

diag=${NESTLET_REAL_VM_DIAGNOSTICS:-$(mktemp -d)}
mkdir -p -- "$diag"
[[ -z $(ls -A -- "$diag") ]] || { echo "Diagnostics directory is not empty: $diag" >&2; exit 2; }
diag=$(cd "$diag" && pwd -P)
work=$(mktemp -d)
current=
status=0
cleanup() {
  local code=$?
  trap - EXIT INT TERM
  [[ -z $current ]] || kill -TERM -- "-$current" 2>/dev/null || true
  pkill -KILL -f -- "$work" 2>/dev/null || true
  chmod -R u+rwX -- "$work" 2>/dev/null || true # cache entries are read-only
  rm -rf -- "$work"
  if [[ -e $work ]]; then echo "Cleanup failed: $work remains" >&2; code=1; fi
  exit "$code"
}
trap cleanup EXIT
trap 'echo "Interrupted" >&2; exit 130' INT
trap 'echo "Terminated" >&2; exit 143' TERM

# ---- prerequisites: every problem is reported, none is skipped ----
problems=()
fail() { problems+=("$1"); }
sha() { sha256sum -- "$1" | cut -d' ' -f1; }
pinned() { # file sha256 label
  [[ $(sha "$1") == "$2" ]] || fail "$3 does not match its pinned SHA-256 $2: $1"
}
fixture() { # variable [initramfs-pin]
  local var=$1 dir=${!1:-} f
  [[ -n $dir ]] || { fail "$var is not set"; return; }
  [[ $dir == /* ]] || { fail "$var must be an absolute path"; return; }
  for f in bzImage initramfs.cpio.gz base.qcow2 SHA256SUMS; do
    [[ -f $dir/$f && ! -L $dir/$f ]] || { fail "$var: $dir/$f is not a regular file"; return; }
  done
  (cd "$dir" && sha256sum --strict -c SHA256SUMS >/dev/null 2>&1) || { fail "$var: checksum manifest verification failed in $dir"; return; }
  pinned "$dir/bzImage" "$pin_kernel" "$var kernel"
  pinned "$dir/base.qcow2" "$pin_disk" "$var base disk"
  [[ -z ${2:-} ]] || pinned "$dir/initramfs.cpio.gz" "$2" "$var initramfs"
}
program() { # variable [sha256]
  local var=$1 file=${!1:-}
  [[ -n $file ]] || { fail "$var is not set"; return; }
  [[ $file == /* && -f $file && -x $file && ! -L $file ]] || { fail "$var must be an absolute path to an executable regular file: $file"; return; }
  [[ -z ${2:-} ]] || pinned "$file" "$2" "$var"
}

[[ $(uname -s) == Linux && $(uname -m) == x86_64 ]] || fail "Linux x86-64 is required (found $(uname -s) $(uname -m))"
[[ -c $kvm && -r $kvm && -w $kvm ]] || fail "$kvm is not a readable and writable device"
for tool in rustup git qemu-system-x86_64 qemu-img sha256sum unshare mount ip timeout mktemp pgrep pkill gcc tar jq mkfs.ext4 debugfs; do
  command -v "$tool" >/dev/null || fail "missing tool: $tool"
done
if [[ -n ${PROTOC:-} ]]; then protoc=$PROTOC; else protoc=$(command -v protoc || true); fi
[[ -x ${protoc:-} && $("$protoc" --version 2>&1) == 'libprotoc 36.2' ]] || fail 'protoc 36.2 is required on PATH or in PROTOC'
if command -v rustup >/dev/null; then
  [[ $(rustup run "$toolchain" rustc --version 2>&1) == "rustc $toolchain "* ]] || fail "Rust $toolchain is not installed"
fi
if command -v unshare >/dev/null; then
  unshare --user --map-root-user --net --mount true >/dev/null 2>&1 || fail 'unprivileged user, network and mount namespaces are unavailable'
fi
fixture NESTLET_QEMU_SMOKE_FIXTURE
fixture NESTLET_CONTROL_SMOKE_FIXTURE
fixture NESTLET_NETWORK_FIXTURE
fixture NESTLET_LEGACY_CONTROL_FIXTURE "$pin_legacy"
program NESTLET_NETWORK_HELPER
program NESTLET_OCI_HELPER
program NESTLET_FOREGROUND_AGENT "$pin_agent"
program NESTLET_CLI_SMOKE_SHELL
if [[ -x ${NESTLET_CLI_SMOKE_SHELL:-} ]]; then
  applets=$("$NESTLET_CLI_SMOKE_SHELL" --list 2>/dev/null || true)
  for applet in sh nslookup wget; do
    grep -qx "$applet" <<<"$applets" || fail "NESTLET_CLI_SMOKE_SHELL lacks the BusyBox applet $applet"
  done
fi
revision=$(git rev-parse HEAD 2>/dev/null) || fail 'cannot determine the tested git revision'
if ((${#problems[@]})); then
  printf 'Missing or invalid prerequisite: %s\n' "${problems[@]}" | tee "$diag/prerequisites.txt" >&2
  echo 'Real-VM verification did NOT run; no real-VM coverage was obtained.' >&2
  exit 1
fi
[[ -z $(git status --porcelain 2>/dev/null) ]] || revision+=-dirty

{
  echo "revision: $revision"
  echo "date: $(date -u +%FT%TZ)"
  echo "host: $(uname -srm)"
  echo "qemu: $(qemu-system-x86_64 --version | head -n 1)"
  echo "qemu-img: $(qemu-img --version | head -n 1)"
  for var in NESTLET_QEMU_SMOKE_FIXTURE NESTLET_CONTROL_SMOKE_FIXTURE NESTLET_NETWORK_FIXTURE NESTLET_LEGACY_CONTROL_FIXTURE; do
    echo "$var=${!var} SHA256SUMS=$(sha "${!var}/SHA256SUMS")"
  done
  for var in NESTLET_NETWORK_HELPER NESTLET_OCI_HELPER NESTLET_FOREGROUND_AGENT NESTLET_CLI_SMOKE_SHELL; do
    echo "$var=${!var} sha256=$(sha "${!var}")"
  done
} | tee "$diag/environment.txt"

# ---- build once, outside the private TMPDIR, so cases only run tests ----
echo '==> build test binaries'
timeout --kill-after=30 "$build_timeout" rustup run "$toolchain" cargo test -p nestlet-runtime \
  --test conformance --test host_grpc --no-run --locked --offline >"$diag/build.log" 2>&1 || {
  tail -n 40 "$diag/build.log" >&2
  echo "Build failed or timed out (see $diag/build.log)" >&2
  exit 1
}

# Every instance directory is created under TMPDIR; anything left there after a case is a leak.
export TMPDIR=$work

summary=()
run_case() { # name expected-conformance-rows -- command...
  local name=$1 rows=$2 start=$SECONDS code=0 reason= log=$diag/$1.log row leaked
  shift 3
  echo "==> $name"
  timeout --kill-after=30 "$case_timeout" "$@" >"$log" 2>&1 &
  current=$!
  wait "$current" || code=$?
  current=
  if ((code == 124 || code == 137)); then reason="timed out after ${case_timeout}s"
  elif ((code)); then reason="exit status $code"
  elif ! grep -qx 'running 1 test' "$log" || ! grep -Eq '^test result: ok\. 1 passed; 0 failed; 0 ignored;' "$log"; then
    reason='the requested test did not run exactly once and pass'
  fi
  # The macOS guest cases cannot run on a Linux host; every other skip or failure is an error.
  if grep -Ev '^macos_[a-z_]+ \| [A-Za-z]+ \| .* \| skipped: missing MacOsGuest$' "$log" | grep -Eq '\| (skipped|failed)'; then reason+="${reason:+; }a case was skipped or failed"; fi
  for row in $rows; do
    grep -Eq "^$row \| [A-Za-z]+ \| .* \| passed\$" "$log" || reason+="${reason:+; }case $row did not report passed"
  done
  leaked=$(find "$work" -mindepth 1 -maxdepth 1 -printf '%f\n')
  if [[ -n $leaked ]] || pgrep -f -- "$work" >/dev/null; then
    reason+="${reason:+; }resources leaked: ${leaked//$'\n'/ }"
    { printf '%s\n' "$leaked"; pgrep -af -- "$work" || true; } >"$diag/$name.leaked"
    pkill -KILL -f -- "$work" 2>/dev/null || true
    chmod -R u+rwX -- "$work" 2>/dev/null || true # cache entries are read-only
    find "$work" -mindepth 1 -maxdepth 1 -exec rm -rf -- {} +
  fi
  if [[ -n $reason ]]; then
    sed 's/^/    | /' "$log" | tail -n 60
    summary+=("FAIL $name ($((SECONDS - start))s): $reason"); status=1
  else
    summary+=("PASS $name ($((SECONDS - start))s)")
  fi
}

conformance() { echo rustup run "$toolchain" cargo test -p nestlet-runtime --test conformance "$1" --locked --offline -- --ignored --exact --nocapture; }
host_grpc() { echo rustup run "$toolchain" cargo test -p nestlet-runtime --test host_grpc "$1" --locked --offline -- --ignored --exact --nocapture; }

run_case readiness guest_ready_and_owned_cleanup -- \
  env NESTLET_TEST_BACKEND=qemu NESTLET_QEMU_SMOKE_FIXTURE="$NESTLET_QEMU_SMOKE_FIXTURE" $(conformance guest_ready_and_owned_cleanup)
run_case legacy-control '' -- \
  env NESTLET_TEST_BACKEND=qemu NESTLET_CONTROL_SMOKE_FIXTURE="$NESTLET_LEGACY_CONTROL_FIXTURE" $(conformance legacy_guest_control_rejected)
run_case guest-conformance 'guest_control guest_process_execution workspace_exec workspace_disk workspace_network_offline workspace_default_dns local_dns_http_https_and_proxy default_dns_forwarder forwarding_collision_and_isolation guest_oci_preparation consumer_api' -- \
  env -u NESTLET_CLI_SMOKE_SHELL NESTLET_TEST_BACKEND=qemu NESTLET_CONTROL_SMOKE_FIXTURE="$NESTLET_NETWORK_FIXTURE" \
  NESTLET_NETWORK_HELPER="$NESTLET_NETWORK_HELPER" NESTLET_OCI_HELPER="$NESTLET_OCI_HELPER" \
  bash crates/nestlet-runtime/tests/fixtures/control/test-default-dns.sh guest_conformance
run_case host-grpc '' -- \
  env -u NESTLET_CLI_SMOKE_SHELL NESTLET_CONTROL_SMOKE_FIXTURE="$NESTLET_CONTROL_SMOKE_FIXTURE" \
  NESTLET_OCI_HELPER="$NESTLET_OCI_HELPER" $(host_grpc real_qemu::real_qemu_host_grpc)
run_case foreground-attach '' -- \
  env -u NESTLET_CLI_SMOKE_SHELL NESTLET_CONTROL_SMOKE_FIXTURE="$NESTLET_CONTROL_SMOKE_FIXTURE" \
  NESTLET_OCI_HELPER="$NESTLET_OCI_HELPER" NESTLET_FOREGROUND_AGENT="$NESTLET_FOREGROUND_AGENT" \
  $(host_grpc real_qemu::foreground::real_qemu_foreground_attach)
for test in real_qemu::cli::real_qemu_native_cli real_qemu::cli::real_qemu_guest_statistics; do
  run_case "${test##*::real_qemu_}" '' -- \
    env NESTLET_CONTROL_SMOKE_FIXTURE="$NESTLET_CONTROL_SMOKE_FIXTURE" \
    NESTLET_OCI_HELPER="$NESTLET_OCI_HELPER" NESTLET_FOREGROUND_AGENT="$NESTLET_FOREGROUND_AGENT" \
    NESTLET_CLI_SMOKE_SHELL="$NESTLET_CLI_SMOKE_SHELL" $(host_grpc "$test")
done

{ echo "revision: $revision"; printf '%s\n' "${summary[@]}"; } | tee "$diag/summary.txt"
if ((status)); then echo "Real-VM verification FAILED; diagnostics: $diag" >&2
else echo "Real-VM verification passed for $revision; diagnostics: $diag"; fi
exit "$status"
