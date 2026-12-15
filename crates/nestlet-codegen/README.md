# nestlet-codegen

protoc plugin that renders the Nestlet API description (`api/`) as SDK source.

- Plugin: `protoc -I api -I api/nestlet/v1 --plugin=protoc-gen-nestlet=<bin> --nestlet_out=<parameter>:<dir> machines.proto`.
  Per input file `<name>.proto` it writes `<name>.ts` and `<name>_wire.ts` (reply messages
  annotated `(nestlet.model)` and enums annotated `(nestlet.enum_model)` as read-only values, and
  the functions that build them from the wire messages) and `<name>_requests.ts` (builders,
  handles, operation table). The parameter is a comma-separated list: `models`, `requests` (both
  when neither is given) and `wire=<dir>`, where the language's own wire bindings are.
- Drift check: `protoc ... --include_imports --include_source_info --descriptor_set_out=set.pb <protos>`,
  then `nestlet-codegen --check set.pb <dir> [parameter]` exits 1 and lists files that differ from
  regeneration. The TypeScript SDK runs it as `npm run check:generated` in `packages/client`;
  `npm run generate` rewrites `packages/client/src/facade`.
- Templates: `templates/*.ts.j2` (minijinja); logic stays in `src/model.rs` (requests) and
  `src/models.rs` (models).
- Tests: `PROTOC=<protoc> cargo test -p nestlet-codegen`; `UPDATE_GOLDEN=1` rewrites `tests/golden/`.
  `committed_sdk_output_is_current` fails when `packages/client/src/facade` is stale.
- Fixture API (not the product API): `tests/fixtures/widgets.proto`.
