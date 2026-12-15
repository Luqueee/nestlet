#!/usr/bin/env bash
# Install pinned CI tools into $RUNNER_TEMP/tools and expose them to later steps.
# Usage: scripts/ci-tools.sh [protoc] [deny] [openspec] [go-plugins] [buf] [api-linter]
set -Eeuo pipefail
tools="${RUNNER_TEMP:-$(mktemp -d)}/tools"
mkdir -p "$tools/bin"
path_file=${GITHUB_PATH:-/dev/null}
env_file=${GITHUB_ENV:-/dev/null}
fetch() { # url sha256 destination
  curl -fsSL --retry 3 -o "$3" "$1"
  echo "$2  $3" | sha256sum -c - >/dev/null
}
for tool in "$@"; do
  case $tool in
    protoc) # 36.2
      fetch https://github.com/protocolbuffers/protobuf/releases/download/v36.2/protoc-36.2-linux-x86_64.zip \
        121f6c7afe1d4d0e3ea6aab9432038599250134cbf4474cb1167d2c7decd4278 "$tools/protoc.zip"
      unzip -q "$tools/protoc.zip" -d "$tools/protoc"
      echo "PROTOC=$tools/protoc/bin/protoc" >> "$env_file" ;;
    deny) # 0.22.3
      fetch https://github.com/EmbarkStudios/cargo-deny/releases/download/0.22.3/cargo-deny-0.22.3-x86_64-unknown-linux-musl.tar.gz \
        f035cdae94653ba549241b4ef9e442b35649e9f7f5c1ee462381571763a9ff8c "$tools/deny.tgz"
      tar xzf "$tools/deny.tgz" -C "$tools/bin" --strip-components=1 cargo-deny-0.22.3-x86_64-unknown-linux-musl/cargo-deny
      echo "$tools/bin" >> "$path_file" ;;
    go-plugins) # protoc-gen-go 1.36.10, protoc-gen-go-grpc 1.5.1 (needs `go`, from setup-go)
      GOBIN="$tools/bin" go install google.golang.org/protobuf/cmd/protoc-gen-go@v1.36.10
      GOBIN="$tools/bin" go install google.golang.org/grpc/cmd/protoc-gen-go-grpc@v1.5.1
      echo "$tools/bin" >> "$path_file" ;;
    buf) # 1.76.0 (needs `go`, from setup-go)
      GOBIN="$tools/bin" go install github.com/bufbuild/buf/cmd/buf@v1.76.0
      echo "$tools/bin" >> "$path_file" ;;
    api-linter) # 2.4.1 (needs `go`; its go.mod asks for Go 1.26, which the go command downloads)
      GOBIN="$tools/bin" go install github.com/googleapis/api-linter/v2/cmd/api-linter@v2.4.1
      echo "$tools/bin" >> "$path_file" ;;
    openspec) # 2.3.0
      npm install --prefix "$tools/openspec" --save-exact --no-audit --no-fund @fission-ai/openspec@2.3.0 >/dev/null
      echo "$tools/openspec/node_modules/.bin" >> "$path_file" ;;
    *) echo "unknown tool: $tool" >&2; exit 2 ;;
  esac
done
