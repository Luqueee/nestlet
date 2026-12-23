# Conformance scenarios

Executable form of the OpenSpec scenarios, as language-neutral data. Every SDK ships a runner for
this format and runs the same scenarios against the same `nestletd`; the OpenSpec files stay
the human specification, the scenarios prove an SDK behaves as it says. (Change
`generate-sdk-from-api-spec`, capability `sdk-conformance`.)

```text
scenario.schema.json    JSON Schema (draft-07) of a suite file
scenarios/*.json        suites, one per area: volumes, images, network, machines, checkpoints, builds, processes, forwarding
fixtures/images/*.tar   OCI layout archives the image scenarios load (fixtures/make-images.mjs regenerates them)
```

Layout choice: `scenarios/` holds only suites so a runner can load every `*.json` there; the schema
and fixtures sit beside it. A suite holds several scenarios because most OpenSpec requirements need
more than one small scenario of the same setup.

## A scenario

```json
{
  "id": "volumes.create-duplicate",
  "title": "A duplicate name fails and leaves the existing volume unchanged",
  "verifies": {"capability": "shared-directory-volumes", "requirement": "Register a host directory", "scenario": "Duplicate name"},
  "requires": ["volumes"],
  "host": ["fake", "real"],
  "fixtures": ["system_disk"],
  "setup": {"system": {"max_machines": 3}},
  "steps": [ ... ]
}
```

| Field | Meaning |
| --- | --- |
| `id` | Unique, `<area>.<kebab-name>`. |
| `verifies` | The OpenSpec scenario this makes executable: `#### Scenario: <scenario>` under `### Requirement: <requirement>` in the spec of `<capability>` (`openspec/specs/<capability>` or an open change's `specs/<capability>`). Exactly one; the check fails when it does not resolve. |
| `requires` | Capabilities (`NegotiateResponse` field names: `volumes`, `images`, `files`, `memory_checkpoint`, `build`, `image_pull`, `bridge_network`, ...) the host must report. A flag counts when true, a limit when nonzero, a list when not empty. |
| `host` | The host kinds the scenario can pass on, `fake`, `real` and/or `engine` (below). |
| `fixtures` | Inputs only the host's environment provides: `system_disk` (the id of a sealed system disk), `system_disk_image` (path of a standalone bootable QCOW2), `oci_archive` (path of a bootable OCI archive), `fault_host` (a host built with the `fault-injection` feature, from `NESTLET_FAULT_HOST_BIN`; a runner without it skips the scenario naming it). A fake host provides none, so a scenario with fixtures is `real` or `engine` only. |
| `setup.system` | Fields of the host's `system` section the scenario needs (`max_machines`, `max_archive_bytes`, and `nat`, a boolean: a fresh host offers NAT unless the scenario says `false`; and `faults`, below). Every scenario starts a fresh host, so none sees what another left. |
| `steps` | Run in order; the first step that does not hold fails the scenario. |

### Faults

`setup.system.faults` (with the fixture `fault_host`) configures the test-only fault points of a host built with `--features fault-injection`; the runner launches `NESTLET_FAULT_HOST_BIN` for such a scenario and skips it, naming `fault_host`, when that is unset or the host is the fake one. Keys: `shutdown_timeout_ms`; `qemu_terminate` (`mode` `ignore` | `delay`, `delay_ms`); `guest_stop` (`mode` `unconfirmed`); `cleanup` (`step` `processes` | `instance_stop`, `mode` `fail` | `delay`, `delay_ms`). Each point takes `times` (fires that often per machine, then the real code runs) and `machine_name` (only machines started with that name). Scenarios assert only what an SDK observes: states, `cleanupFailure` presence, limit accounting and retry results.

## Steps

One step form: a call and what must follow it.

```json
{"call": "createVolume", "args": {"name": {"$unique": "vol"}}, "capture": "volume",
 "expect": {"path": {"$matches": "^/.+$"}, "mounted": false}}
{"call": "start", "args": {"system": "no-such-disk", "cpus": 0, "memoryMiB": 64},
 "error": {"reason": "invalid_argument"}}
{"call": "exec", "on": "m", "args": {"command": ["echo", "x"]}, "expect": {"stdout": {"$text": "x\n"}}}
```

- `call`: an operation name listed in `operations.json` (next to this file),
  with `args` named as the SDK-neutral model names (`memoryMiB`, `path`, `diskId`, ...).
  The check refuses a name the annotations do not define.
- `on`: the captured machine (or observer) an operation of a handle runs on.
- `capture`: binds the result (the machine, volume, image, snapshot or plain data) to a name that
  later steps, and this step's own `expect`, read with `$var`.
- `expect`: the call succeeds; an object of result path to matcher (`"image.tags"`, `"mounts.0.path"`,
  `"."` is the result). Paths are public model field names in lowerCamelCase; an SDK converts them
  to its own convention. Sizes are numbers, times ISO-8601 strings, byte results bytes.
- `error`: the call fails with this `reason`, an `ErrorReason` of `errors.proto` in lowercase
  without the prefix (`volume_in_use`). `metadata` (the `ErrorInfo` details, e.g. `volume`,
  `bridge`) and `detail` (the host text some SDKs expose: build and commit diagnostics only) are
  optional. A step has `expect` or `error`, never both.

- `background`: `{"background": {"name": "server", "withinMs": 30000}}` starts the call without
  waiting, so the next steps run while it is in progress (a server in the guest while a client
  connects, a process while its machine is stopped). Its `expect`, `error` and `capture` apply when
  the scenario reaches `{"await": "server"}`, a step of its own. The bound is mandatory: a call
  still running after `withinMs` fails the scenario, and so does one never awaited or one left
  running when an earlier step failed. A runner whose SDK can cancel a call cancels it (Go, Python); one that
  cannot (TypeScript) leaves it to the host's teardown, which every scenario ends with. A
  background step cannot `retry`, and a step reads what it captured only after the await.
- `retry`: `{"retry": {"withinMs": 8000}}` (or `{"$var": ...}`, `{"$add": [...]}`) repeats the step
  every 200 ms until its `expect` or `error` holds or the bound has passed; the last mismatch is
  reported. For a state the host reaches on its own time, such as the reclaim of an abandoned machine.

Reasons are the contract, never messages. The SDK runners check the observed structured reason and
every metadata field named by a scenario. Local input validation is reported as `invalid_argument`.
Failures without structured details do not satisfy a scenario that expects a reason.

### Value forms

Anywhere in `args`, `expect` and `metadata` an object with one `$` key is a value:

| Form | Value |
| --- | --- |
| `{"$var": "volume.name"}` | A captured name and a dotted path into it (`.length` of a list works). |
| `{"$add": [a, b]}` | Sum of numbers (`a + 1`). |
| `{"$unique": "vol"}` | `vol-<random>`; the same prefix is the same value within a scenario. |
| `{"$fixture": "system_disk"}` | A declared fixture of the host. |
| `{"$file": "images/good.tar"}` | The path of a file under `fixtures/`. |
| `{"$scratch": "saved.tar"}` | A path in the scenario's own temporary directory. |
| `{"$tree": {"a.txt": "x", "l": {"link": "../o"}}}` | A temporary directory holding those files and symbolic links. |
| `{"$bytes": {"length": 1048583}}` | Bytes where byte *i* is *i* mod 256. |

### Matchers

A matcher is a literal (deep equality; bytes compare by content) or one of: `{"$ne": v}`,
`{"$gt": n}`, `{"$length": n}` (list, string or bytes), `{"$matches": "regex"}` (string, or bytes decoded as UTF-8; unanchored, and only syntax both JavaScript and RE2 read),
`{"$text": "s"}` (bytes decoded as UTF-8 equal `s`), `{"$exists": bool}`.

### Operations

Arguments of the operations the scenarios use; a runner maps each to its SDK's call.
Operations of a machine handle take `on`.

| Operation | `args` | Result |
| --- | --- | --- |
| `negotiate` | | capabilities (`volumes`, `machineLeaseMs`, `hostId`, ...) |
| `openDisk` | `id` | system disk |
| `start` | `name?`, `system?` \| `image?` \| `snapshot?` (handle or name), `cpus?`, `memoryMiB?`, `network?`, `mounts?: [{volume, path, readOnly?, guestUid?, guestGid?}]`, `networkTimeoutMs?`, `forward?` (guest TCP port, needs `network` nat), `lease?`, `detached?` (the machine outlives its client until deleted; not with `lease`) | machine (`forward`: `address`, `port`, `guestPort`) |
| `inspect`, `stop`, `destroy` | `destroy` also accepts `id` without a handle | machine (`id`, `name`, `state`, `mounts`, `imageDigest`) |
| `restart` | `options?` | machine |
| `machines.own`, `machines.ownership` | `id` | `code` the host answers an owner stream with (`FailedPrecondition` for a detached machine) / `ownershipMode` it reports (`OWNERSHIP_MODE_DETACHED`); both through the generated gRPC client |
| `abandon` | | machine (the owner stops keeping it alive; nothing is destroyed) |
| `client.close`, `client.connect` | | close the current client, then connect a new client to the same host; abandon retained handles before closing if they must survive |
| `host.restart` | | end the scenario's real `nestletd` with SIGTERM and require exit status 0, start a new host on the same configuration, store, data directory and cache, and replace the current client with a fresh connection to it; other variables are kept, handles of the old client are obtained again with `open`; real hosts only |
| `open` | `id` | observer (`id`, `name`, `state`, `mounts`, `ip`, `network`, `imageDigest`): read-only, owns nothing |
| `refresh` | on an observer (which also takes `run`) | observer, as the host reports it now |
| `exec` | `command` (string: shell; list: argv), `options?` (`timeoutMs`, `maxOutputBytes`) | `exitCode`, `signal`, `stdout`, `stderr`, `stdoutTruncated`, `stderrTruncated` |
| `run` | `command` (argv list), `options?` (`env`, `cwd`, `user`, `terminal: {rows, cols}`, `imageDefault`: with an empty `command`, the image's default), `input?: [{stdin: bytes\|string, after?} \| {resize: {rows, cols}, after?} \| {eof: true, after?}]` fed in order (stdin is open only with `input`), `killAfterMs?` | `exitCode`, `signal` (one of them, absent when killed), `stdout`, `stderr`, `killed` |
| `connect` | `host`, `port`, `timeoutMs?` | `connected`, and for a connection that served: `status`, `body` of one HTTP GET `/` (host-local: no API operation) |
| `files.read` / `files.write` | `path` (, `data`, `options?`: `maxBytes`, `mode`) | bytes / `sizeBytes` |
| `seal` | `diskId` | system disk |
| `fork` | `options?` (`volumeMode?`: `shared` or `copy`) on a machine, or `source` (machine or id) | machine |
| `snapshot` / `commit` | `name` / `tag`, `options?` (`memory?`, `volumeMode?` for a snapshot) on a machine | snapshot / image |
| `openSnapshot`, `removeSnapshot`, `restore` | `snapshot` (handle or name) | snapshot / machine |
| `listSnapshots` | | list |
| `createVolume` | `name`, `path?` | volume (`id`, `name`, `path`, `mounted`) |
| `openVolume`, `removeVolume` | `volume` (handle or name) | volume |
| `images.load` / `images.save` | `path` (, `tag?`) / `image`, `path` | image |
| `images.list`, `images.prune` | | list / `removedDigests`, `reclaimedBytes` |
| `images.inspect`, `images.tag`, `images.remove` | `image` (handle, tag or digest) (, `tag`) | `image`, `layers`, `config` / image / `contentDeleted` |
| `images.pull` | `reference`, `platform?` | image |
| `buildImage` | `tag`, `plan: {base, steps: [{run} \| {env} \| {workdir} \| {copy: {source, destination}}]}` or `dockerfile`, `context?`, `ignore?`, `network?`, `cache?`, `timeoutMs?` | image |

`run` is the SDK's process API (spawn, stream, wait) driven to its end: the runner reads stdout and
stderr while it feeds `input`. An item with `after` (a string) is sent only once the stdout read so far contains it, as a person types the next command after the answer to the last; the step fails, naming the text and the output so far, when stdout ends or 10 s pass without it. `killAfterMs` ends the process through the SDK (kill, `Close`).
`killed: true` is then the whole result: an error other than the one that kill causes is a failure.
A terminal merges stderr into `stdout` (`\r\n` line ends) and `stderr` is empty. `connect` reports a
refused or silent endpoint as `connected: false`, which is what a released forward looks like.

`network` is `"dhcp"` or `{"mode": "dhcp"|"static"|"nat", "bridge"?, "address"?, "gateway"?, "dns"?}`.

## Host kinds

A run uses one host kind and says so in its report; a claim of conformance names it.
External fake and real runs start a fresh `nestletd` for each scenario. Embedded runs create a private in-process runtime.

- **fake**: a placeholder install directory (`XDG_DATA_HOME`) and a stand-in for QEMU that exits at once (the same host as
  `test/support/fake-host.mjs`). No guest boots, so it serves what the host decides alone: the
  catalog, volumes, capability reports and every refusal made before a boot. It approves the bridge
  `br0` and sets no default bridge.
- **real**: QEMU/KVM guests, from the lab of the real-host tests (`NESTLET_HOST_BIN`,
  `XDG_DATA_HOME` (an install-shaped guest directory), ..., `NESTLET_SYSTEM_DISK_ID`; `NESTLET_OCI_ARCHIVE` and `NESTLET_BUILD_DISK_ID`
  enable the scenarios that need them). Docker Hub is its one registry.

## Skipping and the report

Per scenario a runner reports **passed**, **failed** or **skipped**. A scenario is skipped, with
the reason, when its `host` lacks the host kind, when the host does not provide a declared fixture,
or when the host does not report a `requires` capability (the capability is named). Nothing is
skipped silently, and a failed scenario fails the SDK's verification.

The SDK runners print a summary and write JSON:
`{host, execution, sdk, startedAt, outcomes: [{id, title, verifies, host, execution, status, cause?, reason?, notes, durationMs}]}`.

`execution` describes the configured path, including for skipped scenarios: `mode`, `transport`,
`connection`, and `host`. Fake and real runs use an explicit Unix socket. An `engine` run lets
the SDK select the host, so its reported host is `unknown`; it does not prove which host ran.

## Running

In `sdks/typescript` (after `npm run build`):

```sh
npm run check:conformance   # schema, unique ids, every `verifies` resolves to a real scenario heading,
                            # operations, capabilities, reasons, variables and fixtures exist
npm run conformance:fake    # needs the built host: NESTLET_HOST_BIN or target/debug/nestletd
npm run conformance:real    # the lab environment of `npm run test:real`; opt in
# The image scenarios (images.prune among them) assume an empty image catalog: use a fresh
# NESTLET_SYSTEM_DISK_STORE, or the prune will also remove what the lab keeps in its images/.
```

`npm run verify` runs the check and the fake run.

## Not expressible as data

Not ported, with the reason; the TypeScript and Rust tests that cover them stay.

- **Owner loss** (`test/real/owner-reclaim`, `restart` "owner goes silent", volume "Owner crash", a
  guest that dies mid-command): need to kill or stall the process that holds the owner stream, or
  the QEMU of a guest, and to count the host's processes. The format has no step that acts on a
  process. A client that gives up a machine on purpose is expressible: `abandon` and `open`
  (`machines.abandon-is-reclaimed`); a detached machine outlives its creator until deleted
  (`machines.detached-outlives-its-creator`); a lease can also outlive a closed client and be recovered by a
  newly connected client (`machines.lease-outlives-its-creator-client`).
- **Cancellation** of a start, a build, a restart or an upload, and closing the client mid-start:
  an abort signal is a language feature and the checks count host processes. Cancelling a process
  is expressible (`run` with `killAfterMs`, `processes.cancel-ends-the-guest-process`), as is a
  machine that stops under a running process (`background`).
- **Processes and forwards not covered by a scenario**: `unsupported_capability` (a host without
  `machine_process`, a guest agent without foreground processes, a host without `tcp_forward`; the
  configured real guest must support foreground processes), the guest's refusal of a missing executable or
  directory, a client that disconnects without cancelling, an unconfirmed termination
  (`CleanupFailed`), and port release after owner loss.
- **Fault injection** (replay of `start` after a lost connection, UNAVAILABLE retries, chunk sizes,
  an uploaded file that shrinks): need a transport that misbehaves on purpose.
- **Rewording** (error-reasons "Message reworded"): needs a host whose text changes while its reason does not.
- **Local behavior of one SDK**: builder and plan types, `MachineConfigError` fields, frozen
  handles, `await using`, wrong-kind arguments refused before a request, a handle issued by another
  host (the TypeScript SDK refuses it locally; the host side is a Rust test).
- **Needs an environment a scenario cannot describe**: a pull from a permitted registry (a registry
  fixture or Docker Hub), guest-confirmed DHCP and static addressing (a lab bridge with DHCP,
  `lan-lab.mjs`), multi-megabyte archives.
- **Not ported yet** (expressible, need the build VM or the `/workload` image fixture): build cache,
  ignore rules and offline builds, image machines and their files.
- **No OpenSpec scenario to verify**: file bounds and missing paths (`file_too_large`,
  `file_not_found`), archive size limits and the generic `resource_exhausted` of `loadImage`. Add
  the scenario to the OpenSpec spec first, then the data.

## Adding a scenario or a language

A scenario: pick the OpenSpec scenario it verifies (add it to the spec first if none fits), write it
in the suite of its area, run `npm run check:conformance` and `npm run conformance:fake`. A new
SDK: implement the value forms, matchers and the operation table above, read every
`scenarios/*.json`, apply the skip rules, and write the report; the TypeScript runner
(`sdks/typescript/test/conformance`) is the reference.

## Not covered

No scenario verifies, and no run claims conformance for:

- **NAT networking** (`network.mode: "nat"`) beyond the loopback forward of
  `forwarding.serves-a-guest-port-and-releases-it`: nothing checks the guest's uplink.
- **Real-host processes and forwarding on this lab's system disk**: they need a guest agent with
  `guest_foreground` (rebuild the system disk, README of `tests/fixtures/system-disk`); with an older
  agent they fail with `unsupported_capability`, not skip. They have run on a real host only when
  a report says so.
- **VZ and macOS hosts**: every run uses the QEMU/KVM `nestletd` (or its stand-in) on Linux.
- **Other guests**: only the Linux guests of the lab (busybox images, the sealed system disk).

## The `engine` host kind

For embedded runs use `--host embedded` in TypeScript or `--host engine` in Go and Python. The SDK creates an in-process runtime without a daemon in an isolated environment with an empty `PATH` and XDG directories. It uses its packaged engine; `NESTLET_OCI_ARCHIVE` supplies the OCI fixture and `NESTLET_TEST_SYSTEM_DISK` supplies a standalone QCOW2 with the Nestlet guest agent. Each applicable system-disk scenario imports that image into its own client. Unsupported setup or missing fixtures are reported as skips. Each client closes at the end of its scenario.
