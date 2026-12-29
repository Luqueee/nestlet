# Go SDK

Start disposable Linux virtual machines from Go, run commands in them and read the output. The SDK
covers machines, volumes, OCI images, snapshots and image builds. It can run its runtime in-process
or connect to an explicitly selected host. It is experimental.

```sh
go get github.com/Luqueee/nestlet/sdks/go/src
```

[Guide](https://luqueee.dev/docs/nestlet/go/) · [API reference](https://luqueee.dev/docs/nestlet/reference/go-api/) · [Platform compatibility](https://luqueee.dev/docs/nestlet/compatibility/) · [Security](https://luqueee.dev/docs/nestlet/security/)

The package is `nestlet`. See [`../README.md`](../README.md) for the contract every SDK meets.

## Example

The embedded runtime requires Linux x86-64, cgo, access to `/dev/kvm` and user namespaces. An embedded build contains
its matching native library and engine assets; the SDK adds roughly 130 MiB of build inputs and increases
the application binary size. Running the application does not download them or require `nestletd`.
The repository includes development artifacts so a clean checkout can build the Go SDK. To refresh them
after changing the native runtime, build `nestlet-ffi`, then run
`bun scripts/engine/embed-go.ts --dev ENGINE_DIR target/release/libnestlet_ffi.a` from the repository root.
Release preparation replaces development artifacts with an attested engine; development artifacts are
not accepted for release.

On an Apple Silicon Mac, install a [macOS host](https://github.com/tinfra-dev/nestlet/blob/main/docs/runtime/README.md#macos-host) with `nestlet daemon install` and pass the socket it prints to `Dial`. It needs a host 0.7.3 or later and an SDK newer than 0.8.2.

The Go SDK is not supported on Windows.

```go
package main

import (
	"context"
	"errors"
	"fmt"
	"log"

	nestlet "github.com/Luqueee/nestlet/sdks/go/src"
)

func main() {
	ctx := context.Background()

	machine, err := nestlet.Start(ctx, "alpine")
	if err != nil {
		log.Fatal(err)
	}

	result, runErr := machine.Exec(ctx, nestlet.Argv("uname", "-a"), nil)
	if err := errors.Join(runErr, machine.Destroy(ctx)); err != nil {
		log.Fatal(err)
	}
	fmt.Printf("%s", result.Stdout)
}
```

The same code is `src/example_test.go`, which `go vet` compiles, so it cannot drift from the API.

Tests: those that need only the public API are in `tests/` (`tests/unit` against the fake gRPC host in `tests/fakehost`, which `src` tests share; `tests/real` for opt-in embedded KVM tests). The ones that touch unexported code stay beside it in `src/`, because Go compiles package-internal tests only from the package directory. `example_test.go` stays in `src/` so the examples appear in `go doc`.

- `OpenLocal(ctx)` exposes the full client API on an in-process runtime shared with local machines and snapshots. Close it when finished, and keep it open while using machines started through its builder.
- `Connect(ctx)` creates a client with its own in-process runtime, initialized on the first RPC. It does not look for a daemon or fall back to a socket. `DataDir(dir)` selects where images and disk snapshots are kept (`NESTLET_DATA_DIR` for local machines) and `ImageCacheLimitMiB(n)` how much space images may take. Local setup errors include the missing prerequisite or artifact. Close the client when finished; `Close` waits for runtime shutdown.
- `Dial(path)` connects to the host's Unix socket, which only the host's user can reach. `DialTCP(address)` has no TLS or credentials: use it only toward a tunnel you trust.
- A machine has no network unless the builder says so: `.Network(plan)` with `nestlet.Bridge("br0").DHCP()`,
  `.Static(...)` or `nestlet.NAT()` (check `client.Negotiate(ctx)` for what the host offers).
- `Exec` returns the exit code and output; a nonzero exit is not an error. Transport and host
  failures are `*nestlet.Error` values with a `Kind`.
- `client.OpenMachine(ctx, id)` returns a read-only `*MachineObserver` (`ID`, `Name`, `State`, `Mounts`,
  `Network`, `IP`, `ImageDigest`, `Refresh`, `Workload`, `Spawn`) with no owner stream: closing the client or the observer never
  changes the machine, and an unknown or reclaimed ID is a `KindNotFound` error. `machine.Abandon()` stops
  keeping an owned machine alive; the host reclaims it within `MachineLeaseMs`. An embedded runtime also
  releases its machines when the client closes.
- Embedded runtimes reject detached machines because their resources cannot outlive the client.
  An explicitly selected external host retains its existing detached-machine behavior.
- `client.ImportSystemDisk(ctx, nestlet.SystemDiskSource{Path: "./ubuntu.qcow2", ID: "base", Role: "server"})`
  copies a standalone QCOW2 into the embedded runtime. It must contain a bootable system with the
  Nestlet guest agent. The original file is not changed; the imported disk disappears
  on client close. Memory snapshots require a system-disk machine. Explicit external hosts use their
  own disk stores and reject this local import.
- `machine.Snapshot(ctx, "ready", nil)` saves the disk of a system-disk or image machine. It stays in the
  data directory, or in the host's store, until `RemoveSnapshot`. `client.Builder("again").Snapshot(ref)` or
  `StartSnapshot(ctx, "ready")` boots a machine from it, with its own resources and network.
  `ListSnapshots` returns both kinds. The files can contain the credentials the disk held.
  A snapshot of a system-disk machine is a full copy of its disk. With an in-process runtime such a machine
  accepts 14 snapshots or forks in its life, then fails with `KindFailedPrecondition`; start a machine from
  the last snapshot to go on.
- `SnapshotOptions{Memory: true}` also saves the RAM of a system-disk machine, for as long as the host runs.
  `Restore` continues it. Neither kind is accepted in the other's place.
- Also on the client: `Fork`, `CreateVolume` / `Builder.Mount`,
  `LoadImage` / `PullImage` / `BuildImage`.
- Volumes are named host directories: `CreateVolume(ctx, name, &VolumeOptions{Path: "/srv/data"})` registers
  one, a nil or empty `Path` makes the runtime create a managed directory, and `Volume.Path` reports it.
  An explicitly selected directory remains after shutdown; an embedded managed directory is volatile.
  `Builder.Mount(volume, "/data", &MountOptions{ReadOnly: true, GuestUID: 1000,
  GuestGID: 1000})` mounts it; a nil option is read-write with guest owner 0:0. Any number of machines mount
  one volume. `RemoveVolume` only unregisters it. A memory snapshot or a `Fork` of a machine with mounts needs
  `VolumeMode: nestlet.VolumeCheckpointModeShared` (the same live directories) or
  `VolumeCheckpointModeCopy` (independent copies); the host refuses without one. A disk snapshot leaves
  mounts out and takes no `VolumeMode`.

## Layout

- `src/`: the package `nestlet`; the generated and the hand-written client files share unexported
  names. What does not depend on the client lives in subpackages that the root re-exports with
  type aliases, so `nestlet.Image`, `nestlet.Bridge` and the rest keep their names.
  - `model/`: the reply models and their wire mappers (`*_gen.go`, generated), plus the
    hand-written `reply.go`, `support.go` and `system_disk.go`. `models_alias_gen.go` in `src/`
    is its generated alias file.
  - `plan/`: the network plan layer (`NetworkPlan`, `Bridge`, `NAT`), written by hand;
    `network_plan.go` aliases it.
  - `*_gen.go`: generated by `crates/nestlet-codegen` (`lang=go`) from `api/`: the model
    aliases and the reason-to-kind table. Never edit.
  - `client.go`, `machine.go`, `errors.go`, `host.go`, `local.go`, `build.go`: the hand-written runtime.
- `wire/`: public messages and gRPC stubs from `protoc-gen-go` and `protoc-gen-go-grpc`,
  committed so `go get` works. Direct callers manage ownership streams, request IDs,
  cancellation and cleanup through the protocol.
- `conformance/`: the runner of the scenarios in `api/conformance`.

## Commands

| | |
|---|---|
| `make generate` | rewrite the generated output (`*_gen.go`, `model/*_gen.go`, `wire`) |
| `make check-generated` | fail when it is stale |
| `make conformance-fake` | scenarios against a fake host (built `nestletd`, QEMU stand-in) |
| `make verify` | `gofmt -l`, `go vet`, `go test`, `check-generated`, `conformance-fake` |
| `make conformance-real` | opt-in, see below |

Tools: `PROTOC` (or `protoc` on `PATH`), `protoc-gen-go` and `protoc-gen-go-grpc` on `PATH` or in
`NESTLET_GO_BIN` (pinned versions: `scripts/ci/tools.ts go-plugins`), Buf, `cargo` (or
`NESTLET_CODEGEN`, a built `nestlet-codegen`). The fake run needs a built `nestletd`:
`NESTLET_HOST_BIN`, or `target/debug/nestletd`.

```sh
export PROTOC=... PATH=$HOME/go/bin:$PATH   # or NESTLET_GO_BIN=<dir with the two plugins>
make -C sdks/go verify
```

## Real host

`make conformance-real` runs the scenarios marked `real` against a real `nestletd` with
QEMU/KVM. It reads the same variables as the TypeScript runner: `NESTLET_HOST_BIN`,
`XDG_DATA_HOME` (a directory laid out like an install:
`nestlet/guest/<version>/{kernel,initramfs.cpio.gz,boot.qcow2,blank.qcow2,qboot.rom}`), `NESTLET_CACHE_DIR`, `NESTLET_SYSTEM_DISK_STORE` (with an empty image catalog),
`NESTLET_SYSTEM_DISK_ID`, `NESTLET_OVMF_CODE`, `NESTLET_OVMF_VARS`; optionally
`NESTLET_BUILD_DISK_ID` (enables builds) and `NESTLET_OCI_ARCHIVE` (the `oci_archive` fixture).
The report is `conformance-report.real.json`.
