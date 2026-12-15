# Tasks

## 1. Layout

- [x] 1.1 Split `api/nestlet/v1/machines.proto` into the service file and domain message files; adapt the runtime build, the plugin outputs and `scripts/build.mjs`. Verify that `cargo test --workspace`, `npm run verify` (all current unit tests unedited) and `check:generated` pass and that `api_description.rs` still covers every message.
- [x] 1.2 Add a check that no file under `api/` exceeds 250 non-blank lines; verify it fails on an oversized fixture.

## 2. buf

- [x] 2.1 Add `buf.yaml`, a pinned install in `scripts/ci-tools.sh`, and `buf format` and `buf lint`; resolve or justify every finding; verify locally and in CI.
- [x] 2.2 Decide the package-versus-directory question; apply it or record the disabled rule with its reason.
- [x] 2.3 Add `buf breaking` against the merge base in CI; verify that a removed field fails and an added field passes.

## 3. api-linter

- [x] 3.1 Add `api-linter.yaml` with the classification of the design, installed by the same script; write the missing comments for `192/has-comments`; verify that the only findings left are the naming rules covered by 4.4 and that each disabled rule has a reason.
- [x] 3.2 Add a check that rejects a disabled rule or exception without a reason; verify with a fixture.
- [x] 3.3 Add the lint job to CI and document how to run both tools locally.

## 4. Wire decisions

- [x] 4.1 Decide and apply integer timestamps versus `google.protobuf.Timestamp` (`142`), with host, generator and SDK changes and `buf breaking` acknowledged for that commit.
- [x] 4.2 Decide and apply unsigned versus signed integers (`141`): unsigned stays (sizes, counts, durations) with a written exception and a descriptor test that keeps it to those fields; no wire or SDK change.
- [x] 4.3 Decide the request id format (`155`) and pagination for list calls (`158`).
- [x] 4.4 Rename services, methods and their request and response messages to the resource-oriented mapping of the design (standard methods plus `VerbNoun` custom methods) across host, generator, `operation` annotations and SDKs; keep every SDK public name; acknowledge `buf breaking` for that commit; verify with the unit tests unedited, the real tests and a clean `api-linter` run with the naming rules on.
- [x] 4.5 Move the files to the directory of their package (`api/nestlet/machines/v1/`, `api/nestlet/host/v1/`) with `git mv`, import by path from `api/` and compile with `-I api` only; turn `PACKAGE_DIRECTORY_MATCH` and `DIRECTORY_SAME_PACKAGE` on. Package, field, service and message names are unchanged, so the wire and the gRPC paths are identical and `buf breaking` reports nothing; the generated files keep their names.
