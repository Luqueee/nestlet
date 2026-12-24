# SDKs

One folder per language: `sdks/<language>/`. SDK models come from the API description in [`api/`](../api), and runners use the scenarios in [`api/conformance`](../api/conformance). `crates/nestlet-runtime` owns machine behavior; each SDK calls it through the shared native ABI or an explicitly selected external host.

| SDK | Folder | Generated facade | Wire bindings |
|---|---|---|---|
| TypeScript | [`typescript`](typescript) | `src/facade` | Generated during build |
| Go | [`go`](go) | `src/*_gen.go`, `src/model/*_gen.go` | `go/wire`, committed for `go get` |
| Python | [`python`](python) | `src/nestlet/_facade` | `src/nestlet/machines`, `src/nestlet/options_pb2.*`, committed |

The SDKs also contain a hand-written runtime and conformance runner. Go wire bindings come from `protoc-gen-go` and `protoc-gen-go-grpc`; TypeScript's protobuf-es output is git-ignored; Python's come from `grpcio-tools` and hold the messages only.

## What every SDK provides

1. **Committed generated output**, produced by `crates/nestlet-codegen` from `api/`, and a command that fails when the committed output is stale.
2. **A hand-written runtime** for native and external transports, owner streams, local file walking and observation policy.
3. **A conformance runner** for `api/conformance`, using only the SDK's public API, that reports each scenario as passed, failed or skipped and distinguishes embedded, external fake and external real runs.
4. **The same four commands**, through the language's own tooling:

| Command | What it does | TypeScript (`sdks/typescript`) | Go (`sdks/go`) | Python (`sdks/python`) |
|---|---|---|---|---|
| generate | rewrite the generated output | `npm run generate` | `make generate` | `make generate` |
| check generated | fail when the generated output is stale | `npm run check:generated` | `make check-generated` | `make check-generated` |
| conformance, fake host | run the scenarios against the fake host | `npm run conformance:fake` | `make conformance-fake` | `make conformance-fake` |
| verify | every check of the SDK, including the two above | `npm run verify` | `make verify` (`gofmt -l`, `go vet`, `go test`, the two above) | `make verify` (`ruff`, `mypy`, `unittest`, the two above) |

The opt-in real-host run (QEMU/KVM, the lab variables below) is `npm run conformance:real` for TypeScript and `make conformance-real` for Go and Python. For embedded execution, use `npm run conformance:embedded` for TypeScript, `go run ./conformance --host engine` for Go or `make conformance-engine` for Python, with `NESTLET_OCI_ARCHIVE` set to the OCI fixture.

The TypeScript and Go SDKs use Buf to generate protocol bindings. Go also needs `PROTOC` and `protoc-gen-go`/`protoc-gen-go-grpc` (pinned in `scripts/ci/tools.ts go-plugins`, found on `PATH` or in `NESTLET_GO_BIN`) for the first two commands. Python needs `PROTOC` and uv, which installs the versions of `sdks/python/uv.lock`. The runners check the exact error `reason` and the `metadata` a scenario lists.

Operating a host for the SDKs (installation, machine ownership, network exposure, sensitive artifacts and rollback): [`../docs/machines/README.md`](../docs/machines/README.md).

## Test backends

- **Fake host**: the real `nestletd` binary with the QEMU stand-in. Build it with `cargo build -p nestlet-runtime --bin nestletd`; an SDK finds it through `NESTLET_HOST_BIN` or `target/debug/nestletd`.
- **Real host**: opt-in, needs QEMU/KVM and the lab environment (`NESTLET_HOST_BIN`, `XDG_DATA_HOME` as an install-shaped guest directory, `NESTLET_CACHE_DIR`, `NESTLET_SYSTEM_DISK_STORE`, `NESTLET_SYSTEM_DISK_ID`, `NESTLET_OVMF_CODE`, `NESTLET_OVMF_VARS`). See [`typescript/README.md`](typescript/README.md#real-host-tests). The image scenarios need an empty image catalog (see `api/conformance/README.md`).
- **Embedded runtime**: uses the SDK's packaged engine without a host socket. Real execution requires Linux x86-64, usable KVM and the relevant fixtures. On an Apple Silicon Mac, install a [macOS host](../docs/runtime/README.md#macos-host) and pass its socket.

## Adding a language

Follow [`ADDING_A_LANGUAGE.md`](ADDING_A_LANGUAGE.md): the steps in order, with the Go SDK as the worked example and the steps that were missing before it was written. The `sdk-layout` capability of `openspec/changes/organize-sdks` is the checklist of what an SDK must provide.
