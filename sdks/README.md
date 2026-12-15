# SDKs

One folder per language: `sdks/<language>/`. Every SDK is generated from the API description in [`api/`](../api) and proven against the same scenarios in [`api/conformance`](../api/conformance). The host (`crates/nestlet-runtime`) owns the behavior; an SDK is a typed, idiomatic way to call it.

| SDK | Folder | Hand-written (non-blank lines, `src` without generated output) | Generated (committed) |
|---|---|---|---|
| TypeScript | [`typescript`](typescript) | 2625 | 1547 (`src/facade`) |
| Go | [`go`](go) | 843 (the runtime: `*.go` without `*_gen.go` and tests) | 2297 (`*_gen.go`) |

Go counts the same way: non-blank lines, generated output excluded. Counted separately and not in the column: the conformance runner (`go/conformance`, 1102; the TypeScript one is `test/conformance`, 705) and the tests (442). The Go wire bindings (`go/internal/wire`, 8248) come from `protoc-gen-go` and `protoc-gen-go-grpc` and are committed because `go get` needs them; they are not counted for either language (TypeScript's protobuf-es output is git-ignored).

## What every SDK provides

1. **Committed generated output**, produced by `crates/nestlet-codegen` from `api/`, and a command that fails when the committed output is stale.
2. **A hand-written runtime** (transport, owner stream, host launch, local file walking, observation policy) kept as small as the annotations allow. Its size is recorded in the table above, counted with the same rule for every language.
3. **A conformance runner** for the scenario format of `api/conformance`, using only the SDK's public API, that reports per scenario passed, failed or skipped and the host kind (`fake` or `real`).
4. **The same four commands**, through the language's own tooling:

| Command | What it does | TypeScript (`sdks/typescript`) | Go (`sdks/go`) |
|---|---|---|---|
| generate | rewrite the generated output | `npm run generate` | `make generate` |
| check generated | fail when the generated output is stale | `npm run check:generated` | `make check-generated` |
| conformance, fake host | run the scenarios against the fake host | `npm run conformance:fake` | `make conformance-fake` |
| verify | every check of the SDK, including the two above | `npm run verify` | `make verify` (`gofmt -l`, `go vet`, `go test`, the two above) |

The opt-in real-host run (QEMU/KVM, the lab variables below) is `npm run conformance:real` for TypeScript and `make conformance-real` for Go; see [`go/README.md`](go/README.md).

The Go SDK needs `PROTOC` and `protoc-gen-go`/`protoc-gen-go-grpc` (pinned in `scripts/ci-tools.sh go-plugins`, found on `PATH` or in `NESTLET_GO_BIN`) for the first two; the Go runner checks the exact error `reason` and the `metadata` a scenario lists, where the TypeScript one sees the error kind and only `property`.

Operating a host for the SDKs (installation, machine ownership, network exposure, sensitive artifacts, rollback and migration from leases): [`../docs/machines/README.md`](../docs/machines/README.md).

## The host

- **Fake host**: the real `nestlet-host` binary with the QEMU stand-in. Build it with `cargo build -p nestlet-runtime --bin nestlet-host`; an SDK finds it through `NESTLET_HOST_BIN` or `target/debug/nestlet-host`.
- **Real host**: opt-in, needs QEMU/KVM and the lab environment (`NESTLET_HOST_BIN`, `NESTLET_KERNEL`, `NESTLET_INITRAMFS`, `NESTLET_BOOT_IMAGE`, `NESTLET_BLANK_DISK`, `NESTLET_CACHE_DIR`, `NESTLET_IMAGE_DIR`, `NESTLET_SYSTEM_DISK_STORE`, `NESTLET_SYSTEM_DISK_ID`, `NESTLET_OVMF_CODE`, `NESTLET_OVMF_VARS`). See [`typescript/README.md`](typescript/README.md#real-host-tests). The image scenarios need an empty image catalog (see `api/conformance/README.md`).

## Adding a language

Follow [`ADDING_A_LANGUAGE.md`](ADDING_A_LANGUAGE.md): the steps in order, with the Go SDK as the worked example and the steps that were missing before it was written. The `sdk-layout` capability of `openspec/changes/organize-sdks` is the checklist of what an SDK must provide.
