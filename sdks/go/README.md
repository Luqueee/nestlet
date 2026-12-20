# Go SDK

Go client for a Nestlet host: machines booted from sealed system disks, volumes, OCI images,
snapshots and image builds, over the host's gRPC API on a Unix socket.

```sh
go get github.com/Luqueee/nestlet/sdks/go/src@v0.4.0
```

The package is `nestlet`. See [`../README.md`](../README.md) for the contract every SDK meets.

## Example

Install `nestlet-host` on `PATH` and its guest assets (`nestlet setup`); nothing else is needed.

Without an installed host the SDK can use an **engine**: one directory holding `nestlet-host`, QEMU, firmware and the guest assets, downloaded once from the GitHub release matching this SDK (SHA-256 checked before extraction) into `<user cache>/nestlet/engine/<version>/`. A client with no socket picks, in order: the standard shared socket, `nestlet-host` on `PATH` (a system install is never shadowed), the engine; else a `*SetupError`. Linux x86-64 only, and `/dev/kvm` is still required. A development build pins no engine and downloads nothing, but uses one already in the cache.
An optional `host.json` (`$NESTLET_CONFIG`, else `${XDG_CONFIG_HOME:-$HOME/.config}/nestlet/host.json`)
sets limits for the host. A missing image is pulled from Docker Hub by the host. Managed local
startup is supported on Linux. The SDK starts a host for the application and stops it when its last
operation, client, machine and snapshot are released.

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

	machine, err := nestlet.Start(ctx, "app:latest")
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

Tests: those that need only the public API are in `tests/` (`tests/unit` against the fake gRPC host in `tests/fakehost`, which `src` tests share; `tests/real` for the opt-in real-host test, skipped unless `NESTLET_REAL_MANAGED=1`). The ones that touch unexported code stay beside it in `src/`, because Go compiles package-internal tests only from the package directory. `example_test.go` stays in `src/` so the examples appear in `go doc`.

- `OpenLocal(ctx)` exposes the full client API, including `LoadImage` and `CreateVolume`, on the same managed host without a socket. Close it when finished, and keep it open while using machines started through its builder.
- `Connect(ctx)` returns a client for the host this user would use: the standard socket (the system host's `/run/nestlet/host.sock` when root owns it and something answers there, else `$XDG_RUNTIME_DIR/nestlet/host.sock`) when something accepts connections there (a borrowed host: closing the client never stops it), else a private `nestlet-host --managed` from `PATH`, stopped by `Close`. When no host can run (`nestlet-host` missing, guest assets not installed, `/dev/kvm` unusable) it returns a `*SetupError` naming `nestlet setup`; nothing is downloaded. The former `Launch(HostConfig)` with its `HostAssets` and `Backend` fields is gone: a host's assets, store, firmware and limits are its own (install location and optional `host.json`), so there is nothing for the SDK to pass.
- `Dial(path)` connects to the host's Unix socket, which only the host's user can reach. `DialTCP(address)` has no TLS or credentials: use it only toward a tunnel you trust.
- A machine has no network unless the builder says so: `.Network(plan)` with `nestlet.Bridge("br0").DHCP()`,
  `.Static(...)` or `nestlet.NAT()` (check `client.Negotiate(ctx)` for what the host offers).
- `Exec` returns the exit code and output; a nonzero exit is not an error. Transport and host
  failures are `*nestlet.Error` values with a `Kind`.
- `client.OpenMachine(ctx, id)` returns a read-only `*MachineObserver` (`ID`, `Name`, `State`, `Mounts`,
  `Network`, `IP`, `ImageDigest`, `Refresh`, `Workload`, `Spawn`) with no owner stream: closing the client or the observer never
  changes the machine, and an unknown or reclaimed ID is a `KindNotFound` error. `machine.Abandon()` stops
  keeping an owned machine alive without destroying it: `Close` no longer destroys it and the host reclaims
  it within `MachineLeaseMs`; calls on the handle keep working until the host says otherwise.
- A `CreateMachineRequest` with `OwnershipMode: wire.OwnershipMode_OWNERSHIP_MODE_DETACHED` creates a detached
  machine: no owner stream and no lease, and `Close` does not destroy it. It lives until `DeleteMachine` (or
  `Machine.Destroy`). A detached machine booted from an image is kept when the host stops and the next host lists it
  `STOPPED`, where `RestartMachine` boots it again with its files. `OwnMachine` and `RenewMachineLease`
  on it are `FailedPrecondition`. Another client finds it with `ListMachines` and enters it with
  `OpenMachine(...).Spawn`.
- Also on the client: `Fork`, `Snapshot` / `Restore`, `CreateVolume` / `Builder.Mount`,
  `LoadImage` / `PullImage` / `BuildImage`.
- Volumes are named host directories: `CreateVolume(ctx, name, &VolumeOptions{Path: "/srv/data"})` registers
  one, a nil or empty `Path` makes the host create a managed directory, and `Volume.Path` reports it (a path
  on the host's machine). `Builder.Mount(volume, "/data", &MountOptions{ReadOnly: true, GuestUID: 1000,
  GuestGID: 1000})` mounts it; a nil option is read-write with guest owner 0:0. Any number of machines mount
  one volume. `RemoveVolume` only unregisters it. `Snapshot` and `Fork` of a machine with mounts need
  `VolumeMode: nestlet.VolumeCheckpointModeShared` (the same live directories) or
  `VolumeCheckpointModeCopy` (independent copies); the host refuses without one.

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
  - `client.go`, `machine.go`, `errors.go`, `host.go`, `local.go`, `local_host.go`, `build.go`: the hand-written runtime.
- `wire/`: public messages and gRPC stubs from `protoc-gen-go` and `protoc-gen-go-grpc`,
  committed so `go get` works. Direct callers manage ownership streams, request IDs,
  cancellation and cleanup through the protocol.
- `conformance/`: the runner of the scenarios in `api/conformance`.

## Commands

| | |
|---|---|
| `make generate` | rewrite the generated output (`*_gen.go`, `model/*_gen.go`, `wire`) |
| `make check-generated` | fail when it is stale |
| `make conformance-fake` | scenarios against a fake host (built `nestlet-host`, QEMU stand-in) |
| `make verify` | `gofmt -l`, `go vet`, `go test`, `check-generated`, `conformance-fake` |
| `make conformance-real` | opt-in, see below |

Tools: `PROTOC` (or `protoc` on `PATH`), `protoc-gen-go` and `protoc-gen-go-grpc` on `PATH` or in
`NESTLET_GO_BIN` (pinned versions: `scripts/ci/tools.ts go-plugins`), Buf, `cargo` (or
`NESTLET_CODEGEN`, a built `nestlet-codegen`). The fake run needs a built `nestlet-host`:
`NESTLET_HOST_BIN`, or `target/debug/nestlet-host`.

```sh
export PROTOC=... PATH=$HOME/go/bin:$PATH   # or NESTLET_GO_BIN=<dir with the two plugins>
make -C sdks/go verify
```

## Real host

`make conformance-real` runs the scenarios marked `real` against a real `nestlet-host` with
QEMU/KVM. It reads the same variables as the TypeScript runner: `NESTLET_HOST_BIN`,
`XDG_DATA_HOME` (a directory laid out like an install:
`nestlet/guest/<version>/{kernel,initramfs.cpio.gz,boot.qcow2,blank.qcow2}`), `NESTLET_CACHE_DIR`, `NESTLET_SYSTEM_DISK_STORE` (with an empty image catalog),
`NESTLET_SYSTEM_DISK_ID`, `NESTLET_OVMF_CODE`, `NESTLET_OVMF_VARS`; optionally
`NESTLET_BUILD_DISK_ID` (enables builds) and `NESTLET_OCI_ARCHIVE` (the `oci_archive` fixture).
The report is `conformance-report.real.json`.
