#!/usr/bin/env bash
# Deterministic checks of scripts/real-vm-tests.sh with simulated tools, fixtures and a fake
# KVM device. They need no KVM and are NOT real-VM coverage.
set -Eeuo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d)
trap 'pkill -KILL -f -- "$tmp" 2>/dev/null || true; rm -rf "$tmp"' EXIT
project=$tmp/project bin=$tmp/bin
mkdir -p "$project/scripts" "$project/crates/nestlet-runtime/tests/fixtures/control" "$bin" "$tmp/fx"
cp "$root/scripts/real-vm-tests.sh" "$project/scripts/"
for tool in bash env dirname cat ls mkdir mktemp cut grep sed tee find rm tail sort date head timeout pgrep pkill \
  sha256sum sleep wc tr mkfifo; do ln -s "$(type -P "$tool")" "$bin/$tool"; done
stub() { printf '#!/usr/bin/env bash\n%s\n' "$2" >"$bin/$1"; chmod +x "$bin/$1"; }
for tool in qemu-img unshare mount ip gcc tar jq mkfs.ext4 debugfs; do stub "$tool" 'echo "$0 stub"'; done
stub qemu-system-x86_64 'echo "QEMU emulator version 0.0 (stub)"'
stub qemu-img 'echo "qemu-img version 0.0 (stub)"'
stub protoc 'echo "libprotoc 36.2"'
stub uname '[[ ${FAKE_OS:-} ]] && { echo "$FAKE_OS"; exit; }; [[ $1 == -m ]] && echo x86_64 || echo Linux'
stub git 'case $1 in rev-parse) echo 0123456789abcdef0123456789abcdef01234567 ;; esac'
cat >"$bin/rustup" <<'STUB'
#!/usr/bin/env bash
printf '%s | %s\n' "$*" "$(env | grep '^NESTLET_[A-Z_]*FIXTURE=\|^NESTLET_OCI\|^NESTLET_CLI\|^NESTLET_FORE' | sort | tr '\n' ' ')" >>"$LOG"
case $* in
  'run 1.99.1 rustc --version') echo 'rustc 1.99.1 (stub)'; exit ;;
  *--no-run*) [[ ${FAIL_BUILD:-} ]] && { echo 'error: build failed'; exit 101; }; exit 0 ;;
esac
args=("$@"); name=
for i in "${!args[@]}"; do [[ ${args[i]} == --test ]] && name=${args[i+2]}; done
mode=; [[ ${INJECT:-} == "$name":* ]] && mode=${INJECT##*:}
case $name in
  guest_conformance) rows='guest_control guest_process_execution workspace_exec workspace_disk workspace_network_offline workspace_default_dns local_dns_http_https_and_proxy default_dns_forwarder forwarding_collision_and_isolation guest_oci_preparation consumer_api' ;;
  guest_ready_and_owned_cleanup) rows=$name ;;
  *) rows= ;;
esac
[[ $mode == zero ]] && { echo 'running 0 tests'; echo 'test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out'; exit 0; }
echo 'running 1 test'
printf 'test %s ... ' "$name"
if [[ $rows ]]; then
  echo 'case | tier | backend | result'
  for r in $rows; do
    [[ $mode == skip && $r == workspace_exec ]] && echo "$r | Guest | qemu | skipped: missing GuestControl" || echo "$r | Guest | qemu | passed"
  done
fi
[[ $mode == fail ]] && { echo FAILED; echo 'test result: FAILED. 0 passed; 1 failed; 0 ignored;'; exit 101; }
[[ $mode == hang ]] && sleep 30
[[ $mode == leak ]] && mkdir "$TMPDIR/nestlet-1-1"
[[ $mode == leakproc ]] && { mkfifo "$LOG.fifo"; bash -c 'read -t 30 <>"$1"' "$TMPDIR/vm" "$LOG.fifo" >/dev/null 2>&1 & }
echo ok
echo 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out'
STUB
chmod +x "$bin/rustup"
dns=$project/crates/nestlet-runtime/tests/fixtures/control/test-default-dns.sh
printf '#!/usr/bin/env bash\nrustup run 1.99.1 cargo test -p nestlet-runtime --test conformance "$1" --locked --offline -- --ignored --exact --nocapture\n' >"$dns"

fixture() { # directory initramfs-content
  mkdir -p "$1"; printf kernel >"$1/bzImage"; printf disk >"$1/base.qcow2"; printf '%s' "$2" >"$1/initramfs.cpio.gz"
  (cd "$1" && sha256sum bzImage initramfs.cpio.gz base.qcow2 >SHA256SUMS)
}
for name in readiness control network legacy; do fixture "$tmp/fx/$name" "$name"; done
for name in helper oci agent; do printf '%s' "$name" >"$tmp/fx/$name"; chmod +x "$tmp/fx/$name"; done
printf '#!/usr/bin/env bash\nprintf "sh\\nnslookup\\nwget\\n"\n' >"$tmp/fx/busybox"; chmod +x "$tmp/fx/busybox"
sum() { sha256sum "$1" | cut -d' ' -f1; }
export LOG=$tmp/log TMPDIR=$tmp/tmpdir
export NESTLET_QEMU_SMOKE_FIXTURE=$tmp/fx/readiness NESTLET_CONTROL_SMOKE_FIXTURE=$tmp/fx/control
export NESTLET_NETWORK_FIXTURE=$tmp/fx/network NESTLET_LEGACY_CONTROL_FIXTURE=$tmp/fx/legacy
export NESTLET_NETWORK_HELPER=$tmp/fx/helper NESTLET_OCI_HELPER=$tmp/fx/oci
export NESTLET_FOREGROUND_AGENT=$tmp/fx/agent NESTLET_CLI_SMOKE_SHELL=$tmp/fx/busybox
export NESTLET_REAL_VM_KVM_DEVICE=/dev/null
export NESTLET_REAL_VM_PIN_KERNEL=$(sum "$tmp/fx/readiness/bzImage") NESTLET_REAL_VM_PIN_DISK=$(sum "$tmp/fx/readiness/base.qcow2")
export NESTLET_REAL_VM_PIN_LEGACY_INITRAMFS=$(sum "$tmp/fx/legacy/initramfs.cpio.gz") NESTLET_REAL_VM_PIN_AGENT=$(sum "$tmp/fx/agent")
export NESTLET_REAL_VM_CASE_TIMEOUT=60
diag=$tmp/diag realbash=$(type -P bash)

run() { # [VAR=value ...]: runs the script with those variables; output in $tmp/out
  rm -rf "$diag" "$tmp/tmpdir"; mkdir "$tmp/tmpdir"; : >"$LOG"
  env PATH="$bin" NESTLET_REAL_VM_DIAGNOSTICS="$diag" "$@" "$realbash" "$project/scripts/real-vm-tests.sh" >"$tmp/out" 2>&1
}
fails() { # expected-message [VAR=value ...]
  local message=$1 status=0; shift
  run "$@" || status=$?
  [[ $status != 0 ]] || { echo "Expected failure: $message" >&2; cat "$tmp/out" >&2; exit 1; }
  grep -qF -- "$message" "$tmp/out" || { echo "Missing message: $message" >&2; cat "$tmp/out" >&2; exit 1; }
}
no_cargo_test() { ! grep -q -- '--exact' "$LOG"; }

# Success: every command and its fixture inputs, nothing leaked.
run || { cat "$tmp/out" >&2; exit 1; }
[[ $(grep -c '^PASS' "$diag/summary.txt") == 7 && ! $(grep FAIL "$diag/summary.txt") ]]
grep -q '^revision: 0123456789abcdef' "$diag/summary.txt"
[[ -z $(ls -A "$tmp/tmpdir") ]]
for t in guest_ready_and_owned_cleanup legacy_guest_control_rejected guest_conformance real_qemu::real_qemu_host_grpc \
  real_qemu::foreground::real_qemu_foreground_attach real_qemu::cli::real_qemu_native_cli real_qemu::cli::real_qemu_guest_statistics; do
  [[ $(grep -c -- "--exact --nocapture" <(grep -- " $t --locked --offline" "$LOG")) == 1 ]] || { echo "$t not run once" >&2; exit 1; }
done
grep -q "conformance legacy_guest_control_rejected.*NESTLET_CONTROL_SMOKE_FIXTURE=$tmp/fx/legacy" "$LOG"
grep -q "conformance guest_conformance.*NESTLET_CONTROL_SMOKE_FIXTURE=$tmp/fx/network" "$LOG"
grep -q "host_grpc real_qemu::real_qemu_host_grpc.*NESTLET_CONTROL_SMOKE_FIXTURE=$tmp/fx/control" "$LOG"
[[ -s $diag/environment.txt && -s $diag/guest-conformance.log ]]

# Missing or invalid prerequisites fail before any test runs.
fails 'NESTLET_NETWORK_HELPER is not set' NESTLET_NETWORK_HELPER=; no_cargo_test
fails 'NESTLET_LEGACY_CONTROL_FIXTURE is not set' NESTLET_LEGACY_CONTROL_FIXTURE=
fails 'must be an absolute path' NESTLET_CONTROL_SMOKE_FIXTURE=relative
fails 'is not a readable and writable device' NESTLET_REAL_VM_KVM_DEVICE=$tmp/missing-kvm; no_cargo_test
fails 'Linux x86-64 is required' FAKE_OS=Darwin
fails 'does not match its pinned SHA-256' NESTLET_REAL_VM_PIN_LEGACY_INITRAMFS=0
fails 'NESTLET_FOREGROUND_AGENT does not match its pinned' NESTLET_REAL_VM_PIN_AGENT=0
mv "$bin/qemu-img" "$tmp/qemu-img.bak"
fails 'missing tool: qemu-img'; no_cargo_test
mv "$tmp/qemu-img.bak" "$bin/qemu-img"
mv "$tmp/fx/network/base.qcow2" "$tmp/fx/network/base.bak"; printf x >"$tmp/fx/network/base.qcow2"
fails 'NESTLET_NETWORK_FIXTURE: checksum manifest verification failed'; no_cargo_test
mv "$tmp/fx/network/base.bak" "$tmp/fx/network/base.qcow2"
printf '#!/usr/bin/env bash\necho sh\n' >"$tmp/fx/busybox"
fails 'lacks the BusyBox applet nslookup'
printf '#!/usr/bin/env bash\nprintf "sh\\nnslookup\\nwget\\n"\n' >"$tmp/fx/busybox"
mkdir -p "$tmp/occupied" && touch "$tmp/occupied/file"
status=0; env PATH="$bin" NESTLET_REAL_VM_DIAGNOSTICS=$tmp/occupied "$realbash" "$project/scripts/real-vm-tests.sh" >/dev/null 2>&1 || status=$?
[[ $status == 2 ]]

# Build failure, then failures that must not stop later cases or be reported as coverage.
fails 'Build failed or timed out' FAIL_BUILD=1; no_cargo_test
fails 'FAIL guest-conformance' INJECT=guest_conformance:fail
grep -q '^PASS host-grpc' "$tmp/out"; grep -q 'exit status 101' "$tmp/out"
fails 'the requested test did not run exactly once and pass' INJECT=real_qemu::real_qemu_host_grpc:zero
fails 'a case was skipped or failed' INJECT=guest_conformance:skip
fails 'timed out after 1s' INJECT=legacy_guest_control_rejected:hang NESTLET_REAL_VM_CASE_TIMEOUT=1
fails 'resources leaked: nestlet-1-1' INJECT=real_qemu::cli::real_qemu_native_cli:leak
[[ -s $diag/native_cli.leaked && -z $(ls -A "$tmp/tmpdir") ]]
fails 'resources leaked' INJECT=real_qemu::cli::real_qemu_guest_statistics:leakproc
! pgrep -f -- "$tmp/tmpdir" >/dev/null
echo 'Real-VM entry-point regression checks passed (simulated tools; not real-VM coverage).'
