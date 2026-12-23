#!/usr/bin/env bash
# Regenerates the committed generated output of the Python SDK from the API description (api/):
#   src/nestlet/machines/v1, src/nestlet/options_pb2.*  messages, from grpcio-tools (uv.lock)
#   src/nestlet/_facade                                 the reply models and the reason table, from nestlet-codegen
# With --check it writes nothing and fails when what is committed differs from regeneration.
# Tools: uv, PROTOC, and cargo or NESTLET_CODEGEN.
set -Eeuo pipefail
cd "$(dirname "$0")/.."
sdk=$PWD/src/nestlet
repo=$(cd ../.. && pwd)
api=$repo/api
check=0
[[ ${1:-} == --check ]] && check=1
files=$(cd "$api" && ls nestlet/machines/v1/*.proto)

codegen=${NESTLET_CODEGEN:-}
if [[ -z $codegen ]]; then
  cargo build --quiet -p nestlet-codegen --manifest-path "$repo/Cargo.toml"
  codegen=${CARGO_TARGET_DIR:-$repo/target}/debug/nestlet-codegen
fi

scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT

# shellcheck disable=SC2086
uv run --locked python -m grpc_tools.protoc -I "$api" --python_out="$scratch" --pyi_out="$scratch" \
  nestlet/options.proto $files
wire=(machines options_pb2.py options_pb2.pyi)
touch "$scratch/nestlet/machines/__init__.py" "$scratch/nestlet/machines/v1/__init__.py"

parameter=lang=python,wire=nestlet.machines.v1

if ((check)); then
  status=0
  for path in "${wire[@]}"; do
    if ! diff -r -x __pycache__ "$scratch/nestlet/$path" "$sdk/$path"; then
      echo "stale wire module (src/nestlet/$path); run: make generate" >&2
      status=1
    fi
  done
  # shellcheck disable=SC2086
  "${PROTOC:-protoc}" -I "$api" --include_imports --include_source_info \
    --descriptor_set_out="$scratch/api.pb" $files
  "$codegen" --check "$scratch/api.pb" "$sdk/_facade" "$parameter" || status=1
  exit $status
fi

for path in "${wire[@]}"; do
  rm -rf "${sdk:?}/$path"
  cp -R "$scratch/nestlet/$path" "$sdk/$path"
done
# shellcheck disable=SC2086
"${PROTOC:-protoc}" -I "$api" --plugin=protoc-gen-nestlet="$codegen" \
  --nestlet_out="$parameter:$sdk/_facade" $files
