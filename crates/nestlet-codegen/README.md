# nestlet-codegen

protoc plugin that renders the Nestlet API description (`api/`) as SDK source, one language per
module.

## Use

`protoc -I api --plugin=protoc-gen-nestlet=<bin> --nestlet_out=<parameter>:<dir> nestlet/machines/v1/machines.proto`

The parameter is a comma-separated list:

- `lang=typescript|go`: the target language; `typescript` when absent (the TypeScript SDK's
  scripts rely on that default and do not pass it).
- Groups (all when none is given): `models` (reply messages annotated `(nestlet.model)` and enums
  annotated `(nestlet.enum_model)` as read-only values, with the functions that build them from
  the wire messages), `reasons` (the SDK error kind of each reason of an enum whose values carry
  `(nestlet.error_kind)`), `client` (the machines client's operations and builders), `plans`
  (attachment plan constructors) and `requests` (TypeScript: builders, handles, operation table).
- `wire=<where>`: where the language's own wire bindings are (TypeScript: a directory relative
  to the output file; Go: the import path of the package).
- `package=<name>`: the package name of the output (Go; default `nestlet`).
- `model=<import path>`: Go; the models of `nestlet.machines.v1` are written to that subpackage
  (`model/<name>_gen.go`, package `model`) and `models_alias_gen.go` in the output package aliases
  them, with the helpers the client calls (`imageFromWire`, `imageTarget`). Other files keep the
  flat layout.

Files written per input `<name>.proto`:

| Language   | Files |
| ---------- | ----- |
| TypeScript | `<name>.ts`, `_wire.ts`, `_requests.ts`, `_reasons.ts`, `_api.ts`, `_ops.ts`, `_builder.ts`, `_size.ts`, `_plan.ts`, `_planner.ts`, `_plan_wire.ts` |
| Go         | `<name>_gen.go`, `_ops_gen.go`, `_builder_gen.go`, `_plan_gen.go`, `_reasons_gen.go`, and `support_gen.go` once |

## Drift check

`protoc ... --include_imports --include_source_info --descriptor_set_out=set.pb <protos>`, then
`nestlet-codegen --check set.pb <dir> [parameter]` exits 1 and lists the files that differ from
regeneration. TypeScript: `npm run check:generated` in `sdks/typescript` (`npm run generate`
rewrites `src/facade`). Go: `make check-generated` in `sdks/go`.

## Layout

```
src/
  lib.rs, main.rs   plugin protocol, --check, and dispatch on lang=
  core/             language-neutral: reads descriptors and nestlet.* options
    model.rs        the neutral model of a file (requests, rules) and option accessors
    context.rs      Context: extensions, documentation comments, models and enums a file refers to
    names.rs        name conversions and field options shared by languages
    params.rs       the plugin parameter
    mod.rs          the `Language` trait and `Output`
  typescript/       mod.rs (templates and driver), models, ops (+ ops/{builder,streams,options,support}), plans, reasons
  go/               mod.rs (driver and imports), models, ops (+ ops/{builder,streams}), plans, reasons
templates/{typescript,go}/    minijinja templates (TypeScript) and static text (Go)
tests/golden/{typescript,go}/ golden output; fixtures shared in tests/fixtures/
```

## Adding a language

1. `src/<lang>/mod.rs` with a unit struct implementing `core::Language`: `name()` is the value of
   `lang=` and `render(pool, files, params)` returns `(path, content)` for each file. Add it to
   `LANGUAGES` in `src/lib.rs`.
2. Read everything through `core` (`Context`, `model::*` accessors and `Extensions`, `camel`,
   `upper_snake`, `field_opts`); never re-decode options in a language. Put what is
   language-specific in the language: its type mapping, its names (initialisms, casing), its
   documentation-comment syntax (an `impl Docs` in `<lang>/doc.rs`).
3. One module per subject as in the others: `models` (replies, enums, wire mappers),
   `ops` (client operations: argument checks from `validate`/`accepts`, the request each `from`
   fills, the capability gate, deadlines, `via` streams), `plans`, `reasons`. Text that never
   varies (shared argument checks, stream helpers) is a template or a `const`, emitted once.
4. The output of a statically checked language must be formatter-clean by construction (Go:
   `gofmt -l` prints nothing), so the drift check is a byte comparison.
5. Tests: a golden test over `tests/fixtures/*.proto` under `tests/golden/<lang>/`
   (`UPDATE_GOLDEN=1` rewrites), and one that fails when the committed SDK output is stale.
6. The SDK around the output: `sdks/README.md` states the contract (hand-written runtime, the four
   commands, the conformance run).

## Tests

`PROTOC=<protoc> cargo test -p nestlet-codegen`; `UPDATE_GOLDEN=1` rewrites `tests/golden/`.
`committed_sdk_output_is_current` fails when `sdks/typescript/src/facade` is stale (the Go one:
`committed_go_output_is_current`). Fixture API (not the product API): `tests/fixtures/widgets.proto`,
`rigs.proto`.
