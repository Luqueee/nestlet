#!/usr/bin/env bash
# The one command for the checks over the API description under api/ (see api/README.md):
# reasons for every rule decision, buf format, buf lint, api-linter and buf breaking.
# Usage: bash scripts/check-api.sh
# Needs buf and api-linter on PATH (scripts/ci-tools.sh buf api-linter, or api/README.md).
# Environment: API_BASE  revision that `buf breaking` compares with (default origin/main);
#              API_BREAKING=skip  do not run `buf breaking` (the push to main: its pull request
#              already passed it).
set -Eeuo pipefail
cd "$(dirname "$0")/.."
step=prerequisites
trap 'status=$?; echo "API checks failed at: $step (exit $status)" >&2' ERR
for tool in buf api-linter perl; do
  command -v "$tool" >/dev/null || { echo "Missing prerequisite: $tool" >&2; exit 1; }
done
[[ $(buf --version) == 1.76.0 ]] || { echo 'buf 1.76.0 required' >&2; exit 1; }
[[ $(api-linter --version) == 'api-linter 2.4.1' ]] || { echo 'api-linter 2.4.1 required' >&2; exit 1; }
run() { step=$1; shift; echo "==> $step"; "$@"; }

run 'reasons for rule decisions' bash scripts/check-api-reasons.sh
run 'reasons check fixtures' bash scripts/test-check-api-reasons.sh

# `buf format` would rewrite these files, and neither effect is acceptable yet: it sorts their
# imports (`nestlet/options.proto` after the domain files), which changes the descriptor bytes of
# the generated Go SDK, and it expands the one-line `option (nestlet.method)` literals with nested
# messages, which puts machines.proto and machine.proto over the 250-line ceiling (task 1.2). Drop
# a file from this list once it is formatted; a new file is checked from the start.
format_pending=(
  api/nestlet/machines/v1/build.proto api/nestlet/machines/v1/capabilities.proto
  api/nestlet/machines/v1/errors.proto api/nestlet/machines/v1/files.proto
  api/nestlet/machines/v1/image.proto api/nestlet/machines/v1/machine.proto
  api/nestlet/machines/v1/machines.proto api/nestlet/machines/v1/network.proto
  api/nestlet/machines/v1/snapshot.proto api/nestlet/machines/v1/system_disk.proto
  api/nestlet/machines/v1/volume.proto
)
format_args=()
for file in "${format_pending[@]}"; do format_args+=(--exclude-path "$file"); done
run 'buf format' buf format --diff --exit-code "${format_args[@]}"
run 'buf lint' buf lint

# Same proto root as protoc (`-I api`): every import is a path from api/.
step='api-linter'; echo "==> $step"
(cd api && api-linter --config ../api-linter.yaml --set-exit-status -I . \
  nestlet/*.proto nestlet/*/v1/*.proto) > /tmp/check-api-linter.$$ 2>&1 || {
  grep -v 'problems: \[\]$' /tmp/check-api-linter.$$ | grep -v '^- file_path:' >&2 || cat /tmp/check-api-linter.$$ >&2
  rm -f /tmp/check-api-linter.$$; exit 1
}
rm -f /tmp/check-api-linter.$$

if [[ ${API_BREAKING:-} == skip ]]; then
  echo '==> buf breaking (skipped)'
else
  step='buf breaking'; echo "==> $step"
  base=${API_BASE:-origin/main}
  git rev-parse --verify --quiet "$base^{commit}" >/dev/null || { echo "Unknown revision $base for buf breaking (fetch it, or set API_BASE)" >&2; exit 1; }
  against=".git#ref=$base"
  # shortcut: a base from before the move to nestlet/{machines,host}/v1 was two buf modules,
  # which buf cannot compare with one; its image is built with protoc the way it was compiled.
  # Delete this branch once origin/main has the new layout.
  if git cat-file -e "$base:api/nestlet/v1/machine.proto" 2>/dev/null; then
    old=$(mktemp -d); trap 'rm -rf "$old"' EXIT
    git archive "$base" api | tar -x -C "$old"
    (cd "$old/api" && "${PROTOC:-protoc}" -I . -I nestlet/v1 --include_imports --include_source_info \
      -o "$old/base.binpb" $(cd nestlet/v1 && ls ./*.proto | sed 's|^\./||') nestlet/*.proto)
    against="$old/base.binpb"
  fi
  # The base may predate buf.yaml, so the config is given for both sides.
  if ! buf breaking --against "$against" --against-config buf.yaml; then
    ack=$(git log --format=%B "$base..HEAD" | grep -E '^Breaking-API: .+' || true)
    if [[ -z $ack ]]; then
      echo "Breaking changes against $base. A deliberate break is acknowledged by a commit trailer 'Breaking-API: <reason>' in $base..HEAD (api/README.md)." >&2
      exit 1
    fi
    echo "Breaking changes against $base, acknowledged: $ack"
  fi
fi
echo 'API checks completed.'
