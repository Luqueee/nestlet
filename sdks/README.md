# SDKs

One folder per language: `sdks/<language>/`. Every SDK is generated from the API description in [`api/`](../api) and proven against the same scenarios in [`api/conformance`](../api/conformance). The host (`crates/nestlet-runtime`) owns the behavior; an SDK is a typed, idiomatic way to call it.

| SDK | Folder | Hand-written (non-blank lines, `src` without generated output) | Generated (committed) |
|---|---|---|---|
| TypeScript | [`typescript`](typescript) | 2625 | 1547 (`src/facade`) |

## What every SDK provides

1. **Committed generated output**, produced by `crates/nestlet-codegen` from `api/`, and a command that fails when the committed output is stale.
2. **A hand-written runtime** (transport, owner stream, host launch, local file walking, observation policy) kept as small as the annotations allow. Its size is recorded in the table above, counted with the same rule for every language.
3. **A conformance runner** for the scenario format of `api/conformance`, using only the SDK's public API, that reports per scenario passed, failed or skipped and the host kind (`fake` or `real`).
4. **The same four commands**, through the language's own tooling:

| Command | What it does | TypeScript |
|---|---|---|
| generate | rewrite the generated output | `npm run generate` |
| check generated | fail when the generated output is stale | `npm run check:generated` |
| conformance, fake host | run the scenarios against the fake host | `npm run conformance:fake` |
| verify | every check of the SDK, including the two above | `npm run verify` |

## The host

- **Fake host**: the real `nestlet-host` binary with the QEMU stand-in. Build it with `cargo build -p nestlet-runtime --bin nestlet-host`; an SDK finds it through `NESTLET_HOST_BIN` or `target/debug/nestlet-host`.
- **Real host**: opt-in, needs QEMU/KVM and the lab environment (`NESTLET_HOST_BIN`, `NESTLET_KERNEL`, `NESTLET_INITRAMFS`, `NESTLET_BOOT_IMAGE`, `NESTLET_BLANK_DISK`, `NESTLET_CACHE_DIR`, `NESTLET_IMAGE_DIR`, `NESTLET_SYSTEM_DISK_STORE`, `NESTLET_SYSTEM_DISK_ID`, `NESTLET_OVMF_CODE`, `NESTLET_OVMF_VARS`). See [`typescript/README.md`](typescript/README.md#real-host-tests). The image scenarios need an empty image catalog (see `api/conformance/README.md`).

## Adding a language

Add `sdks/<language>/`, extend the generator with that language's templates, implement the runtime and the conformance runner, and provide the four commands. The `sdk-layout` capability of `openspec/changes/organize-sdks` is the checklist; task 6.2 of `generate-sdk-from-api-spec` turns the first real attempt into a longer guide.
