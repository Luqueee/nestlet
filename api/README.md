# API description

`nestlet/*.proto` is the annotation vocabulary, `nestlet/v1/*.proto` the wire API (packages `nestlet.machines.v1` and `nestlet.host.v1`), `google/rpc` and `google/api` vendored copies of googleapis (no language options; the 250-line ceiling and the linters apply to `nestlet/` only), and `conformance/` language-neutral test data. Domain files import each other by bare name (`import "machine.proto"`), as protoc is invoked with `-I api -I api/nestlet/v1`; each file stays under 250 non-blank lines.

## Checks

One command runs them all: `bash scripts/check-api.sh`.

| Check | Config | Rule |
|---|---|---|
| Reasons | `scripts/check-api-reasons.sh` | every disabled rule or exception in `buf.yaml`, `api-linter.yaml` and in-proto `api-linter:` directives has a written reason |
| `buf format` | none | a file under `api/` is in `buf format` style; the files listed in `scripts/check-api.sh` are exempt, with the reason |
| `buf lint` | `buf.yaml` | STANDARD, minus the written exceptions |
| `api-linter` | `api-linter.yaml` | AIP design rules; zero findings, every exception written down |
| `buf breaking` | `buf.yaml` | `WIRE_JSON` and no deleted or renamed service or method, against the base branch |

Tools are pinned: `buf` 1.76.0 and `api-linter` 2.4.1. Install them with Go 1.25 or later (the `api-linter` module asks for Go 1.26, which the `go` command downloads):

```sh
GOBIN=$HOME/nestlet-tools/bin bash -c 'go install github.com/bufbuild/buf/cmd/buf@v1.76.0 &&
  go install github.com/googleapis/api-linter/v2/cmd/api-linter@v2.4.1'
export PATH=$HOME/nestlet-tools/bin:$PATH
bash scripts/check-api.sh
```

CI installs the same versions with `scripts/ci-tools.sh buf api-linter`. Single checks: `buf format -d --exit-code`, `buf lint`, and `api-linter` from `api/`:

```sh
cd api && api-linter --config ../api-linter.yaml --set-exit-status -I . -I nestlet/v1 nestlet/*.proto $(cd nestlet/v1 && ls *.proto)
```

## Rule decisions

A rule is off, or a file exempt from it, only with a comment above the entry saying why. An entry that says `pending task 4.x` waits for that task of `openspec/changes/lint-api-description/tasks.md` (fixes that change the wire or the names); delete it when the task lands. `api-linter` scopes a rule per file, so a new finding of an excepted rule in a listed file is hidden until the entry goes.

The files stay in `api/nestlet/v1` although the packages are `nestlet.machines.v1` and `nestlet.host.v1` (`PACKAGE_DIRECTORY_MATCH` and `DIRECTORY_SAME_PACKAGE` are off): moving them renames every descriptor and generated file, so it is a step of its own.

`buf format` is not yet applied to the domain files of `nestlet/v1`: it sorts their imports, which changes the descriptor bytes of the generated Go SDK, and it expands the one-line `option (nestlet.method)` literals past the size ceiling.

## Names

Services are named `<Name>Service` (`MachinesService`, `WorkspacesService`). A call that creates, reads or deletes one resource is a standard method of AIP-131, 133 and 135: `CreateMachine`, `GetVolume`, `DeleteSnapshot`, `ListImages`. Every other call is a custom method of AIP-136 named `VerbNoun` (`StopMachine`, `RestoreSnapshot`, `PullImage`) with a request `VerbNounRequest` of its own, and a response `VerbNounResponse` or the resource itself when the call returns it. The SDKs keep their public names: they come from `(nestlet.method).operation`, not from the RPC name, and the conformance scenarios use those names. `Machines.Start`, `Inspect`, `Destroy`, `OpenX` and `RemoveX` became `CreateMachine`, `GetMachine`, `DeleteMachine`, `GetX` and `DeleteX`; `Negotiate` became `NegotiateCapabilities`, `ReadFile` and `WriteFile` `DownloadMachineFile` and `UploadMachineFile`, `CommitMachine` `PublishMachineImage` (AIP-162 reserves `Commit` for revisions); `RemoveImage` stays because its report is neither `Empty` nor the image (AIP-135).

## Lists

A list call is paged (AIP-158): the request has `page_size` (0 selects the host default of 100; the host caps it at 1000) and `page_token`, the reply `next_page_token` (empty on the last page). A token is opaque and names the last item returned, so items added or removed between two pages are never repeated or skipped; a token the host did not issue for that call is `INVALID_ARGUMENT`. `(nestlet.method).paginate` makes an SDK operation follow the tokens and return the complete list.

## Wire compatibility

`buf breaking` compares the working tree with the base branch (`origin/main` locally; set `API_BASE` for another revision; in CI the base of the pull request). It fails on a removed or renumbered field, a changed field type, a removed or renamed service or method (the gRPC path) and the other `WIRE_JSON` breaks, and passes for an added field. A deliberate break is acknowledged by a trailer line in a commit of the branch (`origin/main..HEAD`), which names the reason:

```
Breaking-API: Machines.Start is renamed MachinesService.CreateMachine (task 4.4)
```

The checked commits are those of the pull request, so a squash merge must keep the trailer in the message of the squashed commit that the pull request is judged on. The push to `main` skips `buf breaking`: its pull request already passed it.
