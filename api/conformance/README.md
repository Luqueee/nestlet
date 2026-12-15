# Conformance scenarios

Executable form of the OpenSpec scenarios, as language-neutral data. Every SDK ships a runner for
this format and runs the same scenarios against the same `nestlet-host`; the OpenSpec files stay
the human specification, the scenarios prove an SDK behaves as it says. (Change
`generate-sdk-from-api-spec`, capability `sdk-conformance`.)

```text
scenario.schema.json    JSON Schema (draft-07) of a suite file
scenarios/*.json        suites, one per area: volumes, images, network, machines, checkpoints, builds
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
  "verifies": {"capability": "machine-volumes", "requirement": "Volume creation", "scenario": "Duplicate name"},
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
| `host` | The host kinds the scenario can pass on, `fake` and/or `real` (below). |
| `fixtures` | Inputs only the host's environment provides: `system_disk` (the id of a sealed system disk), `oci_archive` (path of a bootable OCI archive). A fake host provides none, so a scenario with fixtures is `real` only. |
| `setup.system` | Fields of the host's `system` section the scenario needs (`max_machines`, `max_volume_bytes`, `max_archive_bytes`). Every scenario starts a fresh host, so none sees what another left. |
| `steps` | Run in order; the first step that does not hold fails the scenario. |

## Steps

One step form: a call and what must follow it.

```json
{"call": "createVolume", "args": {"name": {"$unique": "vol"}, "sizeBytes": 33554432}, "capture": "volume",
 "expect": {"sizeBytes": 33554432, "mounted": false}}
{"call": "start", "args": {"system": "no-such-disk", "cpus": 0, "memoryMiB": 64},
 "error": {"reason": "invalid_argument"}}
{"call": "exec", "on": "m", "args": {"command": ["echo", "x"]}, "expect": {"stdout": {"$text": "x\n"}}}
```

- `call`: an operation name of the API annotations (`(nestlet.method).operation` in `api/nestlet/machines/v1`),
  with `args` named as the SDK-neutral model names (`memoryMiB`, `sizeBytes`, `diskId`, ...).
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

- `retry`: `{"retry": {"withinMs": 8000}}` (or `{"$var": ...}`, `{"$add": [...]}`) repeats the step
  every 200 ms until its `expect` or `error` holds or the bound has passed; the last mismatch is
  reported. For a state the host reaches on its own time, such as the reclaim of an abandoned machine.

Reasons are the contract, never messages. An SDK may expose less than the reason: the TypeScript
SDK exposes the error *kind*, so its runner accepts any reason of the kind the generated table
assigns (`aborted`, `cancelled` and `internal` are all `internal`), treats a refusal before any
request as `invalid_argument`, and checks only `property` of the metadata. Metadata a runner cannot
observe is listed in its report, never dropped silently.

### Value forms

Anywhere in `args`, `expect` and `metadata` an object with one `$` key is a value:

| Form | Value |
| --- | --- |
| `{"$var": "volume.name"}` | A captured name and a dotted path into it (`.length` of a list works). |
| `{"$add": [a, b]}` | Sum of numbers (`maxVolumeBytes + 1`). |
| `{"$unique": "vol"}` | `vol-<random>`; the same prefix is the same value within a scenario. |
| `{"$fixture": "system_disk"}` | A declared fixture of the host. |
| `{"$file": "images/good.tar"}` | The path of a file under `fixtures/`. |
| `{"$scratch": "saved.tar"}` | A path in the scenario's own temporary directory. |
| `{"$tree": {"a.txt": "x", "l": {"link": "../o"}}}` | A temporary directory holding those files and symbolic links. |
| `{"$bytes": {"length": 1048583}}` | Bytes where byte *i* is *i* mod 256. |

### Matchers

A matcher is a literal (deep equality; bytes compare by content) or one of: `{"$ne": v}`,
`{"$gt": n}`, `{"$length": n}` (list, string or bytes), `{"$matches": "regex"}` (string),
`{"$text": "s"}` (bytes decoded as UTF-8 equal `s`), `{"$exists": bool}`.

### Operations

Arguments of the operations the scenarios use; a runner maps each to its SDK's call.
Operations of a machine handle take `on`.

| Operation | `args` | Result |
| --- | --- | --- |
| `negotiate` | | capabilities (`volumes`, `maxVolumeBytes`, `machineLeaseMs`, `hostId`, ...) |
| `openDisk` | `id` | system disk |
| `start` | `name?`, `system?` \| `image?`, `cpus?`, `memoryMiB?`, `network?`, `mounts?: [{volume, path}]`, `networkTimeoutMs?` | machine |
| `inspect`, `stop`, `destroy` | | machine (`id`, `name`, `state`, `mounts`, `imageDigest`) |
| `restart` | `options?` | machine |
| `abandon` | | machine (the owner stops keeping it alive; nothing is destroyed) |
| `open` | `id` | observer (`id`, `name`, `state`, `mounts`, `ip`, `network`, `imageDigest`): read-only, owns nothing |
| `refresh` | on an observer | observer, as the host reports it now |
| `exec` | `command` (string: shell; list: argv), `options?` (`timeoutMs`, `maxOutputBytes`) | `exitCode`, `signal`, `stdout`, `stderr`, `stdoutTruncated`, `stderrTruncated` |
| `files.read` / `files.write` | `path` (, `data`, `options?`: `maxBytes`, `mode`) | bytes / `sizeBytes` |
| `seal` | `diskId` | system disk |
| `fork` | `options?` on a machine, or `source` (machine or id) | machine |
| `snapshot` / `commit` | `name` / `tag`, `options?` on a machine | snapshot / image |
| `openSnapshot`, `removeSnapshot`, `restore` | `snapshot` (handle or name) | snapshot / machine |
| `createVolume` | `name`, `sizeBytes` | volume (`id`, `name`, `sizeBytes`, `mounted`) |
| `openVolume`, `removeVolume` | `volume` (handle or name) | volume |
| `images.load` / `images.save` | `path` (, `tag?`) / `image`, `path` | image |
| `images.list`, `images.prune` | | list / `removedDigests`, `reclaimedBytes` |
| `images.inspect`, `images.tag`, `images.remove` | `image` (handle, tag or digest) (, `tag`) | `image`, `layers`, `config` / image / `contentDeleted` |
| `images.pull` | `reference`, `platform?` | image |
| `buildImage` | `tag`, `plan: {base, steps: [{run} \| {env} \| {workdir} \| {copy: {source, destination}}]}` or `dockerfile`, `context?`, `ignore?`, `network?`, `cache?`, `timeoutMs?` | image |

`network` is `"dhcp"` or `{"mode": "dhcp"|"static"|"nat", "bridge"?, "address"?, "gateway"?, "dns"?}`.

## Host kinds

A run uses one host kind and says so in its report; a claim of conformance names it.
Both kinds are the real `nestlet-host` binary, started fresh for each scenario.

- **fake**: placeholder assets and a stand-in for QEMU that exits at once (the same host as
  `test/support/fake-host.mjs`). No guest boots, so it serves what the host decides alone: the
  catalog, volumes, capability reports and every refusal made before a boot. It approves the bridge
  `br0`, sets no default bridge and limits volumes to 64 MiB; scenarios may rely on that.
- **real**: QEMU/KVM guests, from the lab of the real-host tests (`NESTLET_HOST_BIN`,
  `NESTLET_KERNEL`, ..., `NESTLET_SYSTEM_DISK_ID`; `NESTLET_OCI_ARCHIVE` and `NESTLET_BUILD_DISK_ID`
  enable the scenarios that need them). Docker Hub is its one registry.

## Skipping and the report

Per scenario a runner reports **passed**, **failed** or **skipped**. A scenario is skipped, with
the reason, when its `host` lacks the host kind, when the host does not provide a declared fixture,
or when the host does not report a `requires` capability (the capability is named). Nothing is
skipped silently, and a failed scenario fails the SDK's verification.

The TypeScript runner prints a summary and writes JSON:
`{host, sdk, startedAt, outcomes: [{id, title, verifies, host, status, cause?, reason?, notes, durationMs}]}`.

## Running

In `sdks/typescript` (after `npm run build`):

```sh
npm run check:conformance   # schema, unique ids, every `verifies` resolves to a real scenario heading,
                            # operations, capabilities, reasons, variables and fixtures exist
npm run conformance:fake    # needs the built host: NESTLET_HOST_BIN or target/debug/nestlet-host
npm run conformance:real    # the lab environment of `npm run test:real`; opt in
# The image scenarios (images.prune among them) assume an empty image catalog: point
# NESTLET_IMAGE_DIR at an empty directory, or the prune will also remove what the lab keeps there.
```

`npm run verify` runs the check and the fake run.

## Not expressible as data

Not ported, with the reason; the TypeScript and Rust tests that cover them stay.

- **Owner loss** (`test/real/owner-reclaim`, `restart` "owner goes silent", volume "Owner crash", a
  guest that dies mid-command): need to kill or stall the process that holds the owner stream, or
  the QEMU of a guest, and to count the host's processes. The format has no step that acts on a
  process. A client that gives up a machine on purpose is expressible: `abandon` and `open`
  (`machines.abandon-is-reclaimed`).
- **Cancellation** (aborting a start, a build, a restart or an upload; closing the client mid-start):
  an abort signal is a language feature and the checks count host processes.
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

- **NAT networking** (`network.mode: "nat"`): the lab has no NAT prerequisite (host forwarding and
  an uplink).
- **VZ and macOS hosts**: every run uses the QEMU/KVM `nestlet-host` (or its stand-in) on Linux.
- **Other guests**: only the Linux guests of the lab (busybox images, the sealed system disk).
