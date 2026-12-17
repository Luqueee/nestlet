#!/usr/bin/env bash
# Regenerates the committed generated output of the Go SDK from the API description (api/):
#   wire/*.pb.go             messages and gRPC stubs, from protoc-gen-go and protoc-gen-go-grpc
#   *_gen.go, model/*_gen.go the facade (models, operations, builders, plans, reasons), from nestlet-codegen
# With --check it writes nothing and fails when what is committed differs from regeneration.
# Tools: Buf, PROTOC, the two protoc plugins on PATH (or in NESTLET_GO_BIN) and cargo, or NESTLET_CODEGEN.
set -Eeuo pipefail
cd "$(dirname "$0")/.."
sdk=$PWD/src   # the package directory: the facade is generated into it
repo=$(cd ../.. && pwd)
api=$repo/api
module=github.com/Luqueee/nestlet/sdks/go
wire=$module/wire
check=0
[[ ${1:-} == --check ]] && check=1
[[ -n ${NESTLET_GO_BIN:-} ]] && PATH=$NESTLET_GO_BIN:$PATH
protoc=${PROTOC:-protoc}
# nestlet/host/v1 is the lease service, which has no SDK surface here.
files=$(cd "$api" && ls nestlet/machines/v1/*.proto)

codegen=${NESTLET_CODEGEN:-}
if [[ -z $codegen ]]; then
  cargo build --quiet -p nestlet-codegen --manifest-path "$repo/Cargo.toml"
  codegen=${CARGO_TARGET_DIR:-$repo/target}/debug/nestlet-codegen
fi

scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
include=(-I "$api")

# Generate the public wire package from the shared contract.
(
  cd "$repo"
  buf generate --template buf.gen.go.yaml --output "$scratch" \
    --path api/nestlet/machines/v1 \
    --path api/nestlet/options.proto \
    --path api/nestlet/method.proto
)

# The facade.
parameter="lang=go,models,reasons,client,plans,wire=$wire,model=$module/src/model"
mkdir -p "$scratch/facade"
set_file=$scratch/api.pb
# shellcheck disable=SC2086
"$protoc" "${include[@]}" --include_imports --include_source_info \
  --descriptor_set_out="$set_file" $files

if ((check)); then
  status=0
  if ! diff -r "$scratch/sdks/go/wire" wire >"$scratch/wire.diff"; then
    echo "stale wire bindings (wire); run: make generate" >&2
    head -20 "$scratch/wire.diff" >&2
    status=1
  fi
  "$codegen" --check "$set_file" "$sdk" "$parameter" || status=1
  exit $status
fi

rm -rf wire
cp -r "$scratch/sdks/go/wire" wire
# shellcheck disable=SC2086
"$protoc" "${include[@]}" --plugin=protoc-gen-nestlet="$codegen" \
  --nestlet_out="$parameter:$sdk" $files
