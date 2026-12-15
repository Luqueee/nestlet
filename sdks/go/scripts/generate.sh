#!/usr/bin/env bash
# Regenerates the committed generated output of the Go SDK from the API description (api/):
#   internal/wire/*.pb.go    messages and gRPC stubs, from protoc-gen-go and protoc-gen-go-grpc
#   *_gen.go                 the facade (models, operations, builders, plans, reasons), from nestlet-codegen
# With --check it writes nothing and fails when what is committed differs from regeneration.
# Tools: PROTOC, the two protoc plugins on PATH (or in NESTLET_GO_BIN) and cargo, or NESTLET_CODEGEN.
set -Eeuo pipefail
cd "$(dirname "$0")/.."
sdk=$PWD/src   # the package directory: the facade is generated into it
repo=$(cd ../.. && pwd)
api=$repo/api
module=github.com/Luqueee/nestlet/sdks/go
wire=$module/internal/wire
check=0
[[ ${1:-} == --check ]] && check=1
[[ -n ${NESTLET_GO_BIN:-} ]] && PATH=$NESTLET_GO_BIN:$PATH
protoc=${PROTOC:-protoc}
# workspaces.proto is the lease service, which has no SDK surface here.
files=$(cd "$api/nestlet/v1" && ls ./*.proto | sed 's|^\./||' | grep -v '^workspaces.proto$')

codegen=${NESTLET_CODEGEN:-}
if [[ -z $codegen ]]; then
  cargo build --quiet -p nestlet-codegen --manifest-path "$repo/Cargo.toml"
  codegen=${CARGO_TARGET_DIR:-$repo/target}/debug/nestlet-codegen
fi

scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
include=(-I "$api/nestlet/v1" -I "$api")

# Wire bindings. Every file of the package lands in one Go package; the options of the
# description (package nestlet) in their own.
mapping=()
for f in $files; do mapping+=("--go_opt=M$f=$wire;wire" "--go-grpc_opt=M$f=$wire;wire"); done
for f in nestlet/options.proto nestlet/method.proto; do
  mapping+=("--go_opt=M$f=$wire/options;options" "--go-grpc_opt=M$f=$wire/options;options")
done
# The vendored google/api/field_info.proto has no language options: it is the genproto package.
for plugin in go go-grpc; do mapping+=("--${plugin}_opt=Mgoogle/api/field_info.proto=google.golang.org/genproto/googleapis/api/annotations;annotations"); done
mkdir -p "$scratch/wire"
# shellcheck disable=SC2086
"$protoc" "${include[@]}" \
  --go_out="$scratch/wire" --go_opt=module=$module \
  --go-grpc_out="$scratch/wire" --go-grpc_opt=module=$module \
  "${mapping[@]}" $files nestlet/options.proto nestlet/method.proto

# The facade.
parameter="lang=go,models,reasons,client,plans,wire=$wire"
mkdir -p "$scratch/facade"
set_file=$scratch/api.pb
# shellcheck disable=SC2086
"$protoc" "${include[@]}" --include_imports --include_source_info \
  --descriptor_set_out="$set_file" $files

if ((check)); then
  status=0
  if ! diff -r "$scratch/wire/internal/wire" internal/wire >"$scratch/wire.diff"; then
    echo "stale wire bindings (internal/wire); run: make generate" >&2
    head -20 "$scratch/wire.diff" >&2
    status=1
  fi
  "$codegen" --check "$set_file" "$sdk" "$parameter" || status=1
  exit $status
fi

rm -rf internal/wire
mkdir -p internal
cp -r "$scratch/wire/internal/wire" internal/wire
# shellcheck disable=SC2086
"$protoc" "${include[@]}" --plugin=protoc-gen-nestlet="$codegen" \
  --nestlet_out="$parameter:$sdk" $files
