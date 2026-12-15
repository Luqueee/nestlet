# nestlet-codegen

protoc plugin that renders the Nestlet API description (`api/`) as SDK source.

- Plugin: `protoc -I api --plugin=protoc-gen-nestlet=<bin> --nestlet_out=<dir> nestlet/v1/*.proto`
  (one `<proto>.ts` per input file; options come from `api/nestlet/options.proto`).
- Drift check: `protoc -I api --include_imports --descriptor_set_out=set.pb <protos>`, then
  `nestlet-codegen --check set.pb <dir>` exits 1 and lists files that differ from regeneration.
- Templates: `templates/*.ts.j2` (minijinja), one per output section; logic stays in `src/model.rs`.
- Tests: `PROTOC=<protoc> cargo test -p nestlet-codegen`; `UPDATE_GOLDEN=1` rewrites `tests/golden/`.
- Fixture API (not the product API): `tests/fixtures/widgets.proto`.
