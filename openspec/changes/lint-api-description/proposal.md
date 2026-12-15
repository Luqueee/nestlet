# Proposal

## Why

The API description under `api/` is now the source of every SDK (`generate-sdk-from-api-spec`), so a defect in it reaches every language. Today nothing checks it beyond `protoc` accepting it and one descriptor test: `machines.proto` is 878 lines with 50 messages and 30 RPCs in one file, an exploratory run of `api-linter` 2.4.1 found 482 findings in 28 rules (180 missing comments that become public JSDoc, unsigned integers and integer timestamps), and nothing would tell a maintainer that an edit breaks the wire for existing hosts.

## What Changes

- Split the API description into files by domain, with a size ceiling, so no file is a wall of text. The service stays in one file; messages move to domain files in the same package.
- Add `buf` (format, lint, breaking-change detection against the base branch) and `api-linter` (AIP design rules) as pinned checks over `api/`, locally and in CI.
- Keep a small, reviewed configuration for each tool. Every rule that is turned off carries a written reason; every rule that stays on is satisfied or has a dated exception.
- Name the API by resources and standard methods (`Create`, `Get`, `List`, `Delete`), with AIP custom methods (`VerbNoun`) for the actions that are not standard, instead of switching the naming rules off. SDK-facing names do not change: they come from the `operation` annotation.
- Make the rules whose fix changes the wire (integer timestamps, unsigned integers, pagination, request id format) explicit decisions, one at a time, instead of side effects of enabling a linter.
- No change to runtime behavior in the first step.

## Capabilities

### New Capabilities
- `api-linting`: which checks run over the API description, how they are configured and justified, and what blocks a change.
- `api-naming`: the resource-oriented naming of services, methods, requests and responses.
- `api-layout`: how the description is divided into files and where each kind of definition lives.

### Modified Capabilities
- None. The existing capabilities `api-description` and `sdk-generation` of `generate-sdk-from-api-spec` are unchanged; this change adds checks around them.

## Impact

- `api/nestlet/v1/*.proto` are split; generated Rust and TypeScript keep their public names. Plugin output files follow the new layout.
- New files: `buf.yaml`, `api-linter.yaml`, a script or workflow step that installs the pinned tools, a CI job.
- Contributors need `buf` and `api-linter` locally, installed by one script, or can rely on CI.
- Out of scope: Markdown or prose documentation of the API, gRPC reflection, REST mappings.
