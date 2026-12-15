# Design

## Context

`api/nestlet/v1/machines.proto` (878 lines, one service, 50 messages) and `workspaces.proto` carry wire definitions plus the Nestlet annotations of `api/nestlet/options.proto`. The generator (`crates/nestlet-codegen`) emits one output per input file and the runtime test `api_description.rs` checks annotation coverage over all compiled descriptors. A measured run of `api-linter` 2.4.1 over the two protos reported 482 findings: 180 `192/has-comments`, 106 `203/field-behavior-required`, 38 `141/forbidden-types`, 35 `127/http-annotation`, 65 request/response/verb naming rules (`136/*`), 15 `142/time-field-type`, 6 `155/request-id-format`, the rest pagination, resource and file-layout rules. `buf` and `api-linter` are not installed in the workspace; Go 1.25 is.

## Goals / Non-Goals

**Goals:**
- Small files with one subject each; a checkable ceiling.
- A lint gate that is honest: a rule off is an argued decision, never a silent default.
- Breaking-change detection for the wire against the base branch.
- Wire-affecting rules decided deliberately.

**Non-Goals:**
- Hiding actions behind `Update`. Actions that are not create, read, list or delete stay explicit custom methods.
- Linting `crates/nestlet-protocol/proto/control_v3.proto` (private host-to-guest protocol) in the first step.

## Decisions

### Layout: one service file, domain message files
`machines.proto` keeps only `service Machines` with its RPC annotations. Messages move to `machine.proto`, `network.proto`, `volume.proto`, `snapshot.proto`, `image.proto`, `files.proto`, `build.proto`, `system_disk.proto` and `capabilities.proto`, all in package `nestlet.machines.v1`. A service cannot be split across files in protobuf; the service file stays long because of annotations, but holds no messages. Ceiling: 250 non-blank lines per file, enforced by a script. Alternative considered: one package per domain. Rejected: it multiplies imports and generated namespaces for no consumer benefit.

### `buf` for format, structure and breaking changes
`buf format --diff --exit-code`, `buf lint` with a rule set close to `STANDARD`, and `buf breaking --against` the merge base. Package versus directory (`PACKAGE_DIRECTORY_MATCH`): the package `nestlet.machines.v1` does not match `api/nestlet/v1/`; the decision is either to move files to `api/nestlet/machines/v1/` or to turn the rule off with a reason. Preference: move, because it also matches the generated import paths other languages expect, but it renames the proto descriptor names and so is its own step (see the plan). `buf breaking` runs with `WIRE_JSON` strictness: the wire is the contract, Go-style source compatibility is not ours to promise.

### `api-linter` for design rules, with a reasoned config
Pinned 2.4.1 (Go binary, `go install` or the release asset). Starting classification of the measured rules:
- Keep: `192/has-comments` (comments become SDK documentation), `216/state-field-output-only`, `158/*` where a `List*` can grow, `191/file-layout`.
- Turn off with reasons: `203/field-behavior-required` (duplicates `nestlet.field`), `127/http-annotation` (gRPC only), `191/java-*` (no Java). The naming rules (`123/*`, `131/*`, `136/*`) stay on: the API adopts them (see Resource naming).
- Decide individually, because the fix changes the wire: `141/forbidden-types` (decided: unsigned stays for sizes, counts and durations, because the type says they are never negative, both SDKs handle unsigned and signed types would change public Go types for no gain; the exception is narrow and `api_description.rs` fails for any other unsigned field), `142/time-field-type` (decided: the three instants, `created_unix_ms` of `Image` and `Snapshot` and `observed_unix_ms` of `NetworkStatus`, became `google.protobuf.Timestamp` fields `create_time`/`observe_time` on new field numbers, with the old numbers and names reserved; the rule still reports the millisecond durations `*_timeout_ms` and `*_lease_ms` by their name, which AIP-142 does not cover, so they are the one reasoned exception), `155/request-id-format` (decided: the six `request_id` fields carry `google.api.field_info.format = UUID4`, from the vendored `google/api/field_info.proto`; the SDKs already generate a UUID and the host keeps accepting any 1-128 bytes, so no behaviour changes; the Go SDK gains the `genproto/googleapis/api` module for the generated annotation package), `158` (decided: `ListImages` and `ListWorkspaces` are paged with `page_size` (int32, 0 selects 100, capped at 1000), `page_token` and `next_page_token`, as an additive wire change. The token is an opaque, versioned keyset cursor: it holds the sort key of the last item returned (image digest, workspace ID) and the list that issued it, so an item added or removed between pages is never repeated or skipped; a malformed or foreign token or a negative size is INVALID_ARGUMENT. The SDK operations keep returning the complete list: `(nestlet.method).paginate` makes both generators follow `next_page_token` until it is empty and fail on a token the host repeats; the host CLI does the same for workspaces).
Exceptions are written next to the rule in `api-linter.yaml`, each with a reason. An unexplained disable fails review by a check that rejects config entries without a reason.

### Resource naming: standard methods plus custom methods
Resources: Machine, Volume, Snapshot, Image (and Workspace in `workspaces.proto`). Standard methods map to today's calls; actions become AIP-136 custom methods named `VerbNoun`, with a request `VerbNounRequest` of its own and a response `VerbNounResponse` or the resource itself when the call returns it. The services are `MachinesService` and `WorkspacesService` (`SERVICE_SUFFIX`). The SDK keeps its public names because the generator takes them from the `operation` annotation, not from the RPC name. Applied mapping (`MachinesService`):

| Before | After | Kind |
|---|---|---|
| `Start` | `CreateMachine` | standard create |
| `Inspect` | `GetMachine` | standard get |
| `Destroy` | `DeleteMachine` | standard delete |
| `Stop`, `Restart` | `StopMachine`, `RestartMachine` | custom |
| `Exec` | `ExecMachineCommand` | custom (the noun is the command it runs) |
| `Fork`, `Seal`, `Own` | `ForkMachine`, `SealMachine`, `OwnMachine` | custom |
| `CommitMachine` | `PublishMachineImage` | custom (AIP-162 reserves `Commit` for revisions of a resource, with `name` and the resource as response) |
| `ReadFile`, `WriteFile` | `DownloadMachineFile`, `UploadMachineFile` | custom, streaming (`Read` is an AIP-131 synonym of `Get`) |
| `OpenDisk` | `GetDisk` | standard get |
| `Snapshot` | `CreateSnapshot` | standard create |
| `OpenSnapshot`, `RemoveSnapshot` | `GetSnapshot`, `DeleteSnapshot` | standard get, delete |
| `Restore` | `RestoreSnapshot` | custom (its response is a report, not the machine) |
| `OpenVolume`, `RemoveVolume` | `GetVolume`, `DeleteVolume` | standard get, delete |
| `CreateVolume` | `CreateVolume` | standard create |
| `ListImages` | `ListImages` | standard list |
| `InspectImage` | `InspectImage` | custom: it returns the image with its layers and config, not the `Image` resource, which AIP-131 requires of a `Get` |
| `RemoveImage` | `RemoveImage` | custom: its report says whether the content went with the tag, so it is neither `Empty` nor the image that AIP-135 requires of a `Delete` |
| `PullImage`, `LoadImage`, `BuildImage`, `SaveImage`, `TagImage`, `PruneImages` | unchanged | custom |
| `Negotiate` | `NegotiateCapabilities` | custom, not tied to a resource (`VerbNoun`) |

Workspace service: `Start`, `Inspect`, `Renew`, `Release`, `Attach`, `List` become `CreateWorkspace`, `GetWorkspace`, `RenewWorkspace`, `ReleaseWorkspace`, `AttachWorkspace`, `ListWorkspaces`; its `WorkspaceStatus` message becomes `Workspace`.
Requests are never shared between methods (`RPC_REQUEST_RESPONSE_UNIQUE`): `MachineRef`, `SnapshotRef`, `VolumeRef`, `ImageRef` and `WorkspaceRef` split into one request per method, with the same fields and numbers. A standard method returns the resource itself, so `buf` keeps `RPC_REQUEST_RESPONSE_UNIQUE` and `RPC_RESPONSE_STANDARD_NAME` off for the two service files, and `api-linter` keeps the request-shape rules of AIP-131, 133 and 135 (resource names, `parent`) and the resource annotations off, each with its reason, because the ids stay flat. `buf breaking` adds `SERVICE_NO_DELETE` and `RPC_NO_DELETE`: `WIRE_JSON` does not see a renamed gRPC path.
Alternatives considered: keep the current verbs and disable the naming rules (rejected: every new method would need its own naming decision and the linter would stop protecting names); reduce actions to `Update` with a field mask (rejected: `Seal` and `Restore` power off a machine or publish a disk, which an `Update` would hide). A message-level rename is a wire break; pre-1.0 and `buf breaking` acknowledged for that one commit.

### Wire-affecting decisions are changes of their own
Each of the four decisions above gets an entry in `tasks.md` with options and a recommendation, done after the host and SDKs are green with the previous wire. Pre-1.0 lets us change them now; `buf breaking` makes the cost visible after.

### One install path
A script (`scripts/ci-tools.sh` already exists for protoc and others) installs pinned `buf` and `api-linter`; local and CI use it. Alternative: npm `@bufbuild/buf` for `buf` only. Rejected as the sole path: `api-linter` has no npm package, and one script is easier to keep in sync.

### Order matters
Splitting files precedes enabling tools, so lint reports have stable paths. Comments precede turning on `192/has-comments`. Wire-affecting rules are last, each separate.

## Risks / Trade-offs

- [`api-linter` rules assume CRUD APIs] → disable by reason; do not bend operations to fit.
- [Splitting changes generated file layout] → the plugin and `check:generated` already regenerate everything; the TypeScript public API and its 210 unit tests stay unchanged.
- [Moving the package directory renames descriptor names] → separate step, after the split, with `buf breaking` disabled for that single commit and the reason recorded.
- [Two tools to install] → one script; CI installs it; local use optional.

## Migration Plan

1. Split files; regenerate; all tests unchanged.
2. Add `buf format` and `buf lint` with the agreed rule set; fix or reason each finding.
3. Add `api-linter` with the classification above; write the missing comments.
4. Add `buf breaking` in CI against the merge base.
5. Decide the wire-affecting rules one by one.

Rollback: remove the CI step; the files and generated output are unaffected.

## Open Questions

- Resolved (task 4.5): the files moved to `api/nestlet/machines/v1/` and `api/nestlet/host/v1/`, and `PACKAGE_DIRECTORY_MATCH` and `DIRECTORY_SAME_PACKAGE` are on.
- Should `control_v3.proto` be linted too, with its own breaking-change policy?
