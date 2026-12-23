# nestlet-codegen

protoc plugin that renders the Nestlet API description (`api/`) as SDK source, one language per
module.

## Use

`protoc -I api --plugin=protoc-gen-nestlet=<bin> --nestlet_out=<parameter>:<dir> nestlet/machines/v1/machines.proto`

The generator writes only two things: the reply models with their wire converters, and the
reason table. Everything else of the SDKs (the machines client, builders, plans, the support
code) is hand-written. The parameter is a comma-separated list:

- `lang=typescript|go|python`: the target language; `typescript` when absent (the TypeScript SDK's
  scripts rely on that default and do not pass it).
- `wire=<where>`: where the language's own wire bindings are (TypeScript: a directory relative
  to the output file; Go: the import path of the package; Python: the package of the `*_pb2`
  modules, absolute as `nestlet.machines.v1` or relative to the output as `..machines.v1`).
- `package=<name>`: the package name of the output (Go; default `nestlet`).
- `model=<import path>`: Go; the models of `nestlet.machines.v1` are written to that subpackage
  (`model/<name>_gen.go`, package `model`) and `models_alias_gen.go` in the output package aliases
  them, with the helpers the client calls (`imageFromWire`, `imageTarget`). Other files keep the
  flat layout.

Reply messages annotated `(nestlet.model)` and enums annotated `(nestlet.enum_model)` become
read-only values with the functions that build them from the wire messages; the reasons of an
enum whose values carry `(nestlet.error_kind)` become the table of their SDK error kinds.

Files written per input `<name>.proto`:

| Language   | Files |
| ---------- | ----- |
| TypeScript | `<name>.ts`, `<name>_wire.ts`, `<name>_reasons.ts` |
| Go         | `<name>_gen.go`, `<name>_reasons_gen.go`, and `models_alias_gen.go` once with `model=` |
| Python     | `<name>.py`, `<name>_reasons.py` |

The Python modules are written for a package next to the hand-written `_errors.py` (with
`invalid_reply`) and `_plans.py` (with `ImageBase`, the base class of the `Image` model); the
`__init__.py` of the output package is hand-written and empty.

## Drift check

`protoc ... --include_imports --include_source_info --descriptor_set_out=set.pb <protos>`, then
`nestlet-codegen --check set.pb <dir> [parameter]` exits 1 and lists the files that differ from
regeneration. TypeScript: `npm run check:generated` in `sdks/typescript` (`npm run generate`
rewrites `src/facade`). Go and Python: `make check-generated` in `sdks/go` and `sdks/python`.

## Layout

```
src/
  lib.rs, main.rs   plugin protocol, --check, and dispatch on lang=
  core/             language-neutral: reads descriptors and nestlet.* options
    model.rs        the extensions and option accessors, enum values and error kinds
    context.rs      Context: extensions, documentation comments, models and enums a file refers to
    names.rs        name conversions and string literals
    params.rs       the plugin parameter
    mod.rs          the `Language` trait and `Output`
  typescript/       mod.rs (templates and driver), models (+ models/fields), reasons
  go/               mod.rs (driver, imports and the alias file), models, reasons
  python/           mod.rs (driver and imports), models (and the table of base classes), reasons
templates/typescript/                minijinja templates of the models and their wire converters
tests/golden/{typescript,go,python}/ golden output; fixtures shared in tests/fixtures/
```

## Adding a language

1. `src/<lang>/mod.rs` with a unit struct implementing `core::Language`: `name()` is the value of
   `lang=` and `render(pool, files, params)` returns `(path, content)` for each file. Add it to
   `LANGUAGES` in `src/lib.rs`.
2. Read everything through `core` (`Context`, `model::*` accessors and `Extensions`,
   `upper_snake`, `quote`); never re-decode options in a language. Put what is
   language-specific in the language: its type mapping, its names (initialisms, casing), its
   documentation-comment syntax (an `impl Docs` in `<lang>/doc.rs`).
3. One module per subject as in the others: `models` (replies, enums, wire mappers) and
   `reasons`. Text that never varies is a template or a `const`.
4. The output of a statically checked language must be formatter-clean by construction (Go:
   `gofmt -l` prints nothing), so the drift check is a byte comparison. Python output is excluded
   from the formatter instead; it is wrapped at 100 columns and passes `mypy --strict`.
5. Tests: a golden test over `tests/fixtures/*.proto` under `tests/golden/<lang>/`
   (`UPDATE_GOLDEN=1` rewrites), and one that fails when the committed SDK output is stale.
6. The SDK around the output: `sdks/README.md` states the contract (hand-written runtime, the four
   commands, the conformance run).

## Tests

`PROTOC=<protoc> cargo test -p nestlet-codegen`; `UPDATE_GOLDEN=1` rewrites `tests/golden/`.
`committed_sdk_output_is_current` fails when `sdks/typescript/src/facade` is stale (the Go one:
`committed_go_output_is_current`; the Python one: `committed_python_output_is_current`). Fixture API (not the product API): `tests/fixtures/widgets.proto`,
`rigs.proto`.
