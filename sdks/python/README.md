# nestlet

Start disposable Linux virtual machines from Python, run commands in them and read the output. A machine starts from a container image, a system disk or a snapshot, with its own kernel. The API is `asyncio` only and typed. This package is experimental.

```sh
pip install nestlet
```

[Guide](https://luqueee.dev/docs/nestlet/python/) · [API reference](https://luqueee.dev/docs/nestlet/reference/python-api/) · [Platform compatibility](https://luqueee.dev/docs/nestlet/compatibility/) · [Security](https://luqueee.dev/docs/nestlet/security/)

It needs Python 3.11 or later. What pip installs depends on the platform:

| Platform | Contents | Where machines run |
| --- | --- | --- |
| Linux x86-64, glibc 2.28 or later | The client and the engine: QEMU, firmware and guest files, about 63 MB to download | In this process, or on a host you name |
| Any other | The client alone | Only on a [host you name](#external-hosts) |

On an Apple Silicon Mac, install a [macOS host](https://github.com/tinfra-dev/nestlet/blob/main/docs/runtime/README.md#macos-host) with `nestlet daemon install` and set `NESTLET_SOCKET` to the socket it prints. It needs a host 0.7.3 or later and an SDK newer than 0.8.2.

The Python SDK is not supported on Windows.

The engine also needs read and write access to `/dev/kvm` and unprivileged user namespaces. It looks for no installed QEMU or `nestletd` and downloads nothing except the images you ask for.

## First machine

```python
import asyncio

from nestlet import Machine


async def main() -> None:
    async with Machine.start(image="python", memory="1GB") as machine:
        result = await machine.exec(["python", "--version"], timeout=10)
        print(result.exit_code, result.stdout.decode())


asyncio.run(main())
```

The first run pulls `python` from Docker Hub; later runs start from the copy on disk. The machine is destroyed at the end of the block, also when the block raises.

`exec` takes a list as the literal arguments and a string as a command for the guest's shell. A nonzero exit code is a result, not an exception. Every duration in the API is in seconds.

## Several machines

A client shares one engine between machines and gives access to images, volumes and snapshots:

```python
import asyncio

import nestlet
from nestlet import Network

CHECK = """
import sys, urllib.request
for line in sys.stdin:
    with urllib.request.urlopen(line.strip()) as reply:
        print(reply.status, line.strip(), flush=True)
"""


async def main() -> None:
    async with nestlet.connect(data_dir="./.nestlet") as client:
        async with client.machines.start(image="python", network=Network.nat()) as machine:
            await machine.files.write("/check.py", CHECK)
            async with machine.spawn(["python", "/check.py"], stdin=True) as process:
                await process.stdin.write("https://pypi.org/\n")
                await process.stdin.close()
                async for chunk in process.stdout:
                    print(chunk.decode(), end="")
                print(await process.wait())


asyncio.run(main())
```

`connect()` opens nothing by itself: the engine starts with the first operation. Use a client on the event loop where you first used it. After `os.fork()` the child cannot use it, so create the client in the process that needs it.

A machine has no network unless you ask for one. `Network.nat()` gives it outgoing connections. For a system-disk machine in the embedded engine, allow a precreated bridge and select it at startup. The standalone QCOW2 must contain a bootable system with the Nestlet guest agent.

```python
async with nestlet.connect(bridges=["br0"]) as client:
    disk = await client.disks.import_file("debian.qcow2", id="debian", role="system")
    async with client.machines.start(system=disk, network=Network.dhcp("br0")) as machine:
        print((await machine.exec(["ip", "addr"])).stdout.decode())
```

Alternatively use `Network.static(address, gateway, bridge="br0")`. The caller needs `CAP_NET_ADMIN` in its network namespace; no daemon is needed. Bridges are denied by default. `bridges` is only for the embedded engine; external hosts manage their own bridge policy.

## Who owns a machine

`start`, `fork` and `restore` can be used in two ways:

- `async with client.machines.start(...) as machine:` destroys the machine at the end of the block.
- `machine = await client.machines.start(...)` leaves that to you: call `await machine.destroy()`, or let the client do it when it closes.

A machine from `Machine.start` has a private client. Destroying it closes that client, which ends the machines forked from it too. If a block raises and the cleanup fails as well, you get an `ExceptionGroup` with both errors.

If the program is killed, an embedded engine ends with it, and so do its machines. An external host reclaims them once it has not heard from the client for `capabilities().machine_lease_ms`. `machine.abandon()` does the same without waiting for the program to end. `client.machines.open(id)` returns a view of a machine that neither keeps it alive nor destroys it.

## Cancellation and timeouts

Cancelling a task cancels its operation on the host. Cancelling a start also destroys the machine if it was already created.

- `exec(..., timeout=10)` is a limit the host applies. It ends the command and raises `OperationError` with the kind `deadline-exceeded`.
- `asyncio.timeout(10)` around any operation cancels it, and raises `TimeoutError`.

The machine keeps running after both.

## Processes

`machine.spawn` starts a process you can talk to while it runs. Leaving its block kills it.

```python
import asyncio

from nestlet import Machine, TerminalSize


async def main() -> None:
    async with Machine.start(image="alpine") as machine:
        async with machine.spawn(["sh", "-c", "ls /etc/alpine-release /missing"]) as process:
            out, err = await asyncio.gather(process.stdout.read(), process.stderr.read())
            print(out, err, await process.wait())

        size = TerminalSize(rows=24, cols=80)
        async with machine.spawn(["sh"], stdin=True, terminal=size) as shell:
            await shell.resize(TerminalSize(rows=50, cols=120))
            await shell.stdin.write("stty size; exit\n")
            print((await shell.stdout.read()).decode())


asyncio.run(main())
```

Output that nobody reads is kept only up to a bound. Past it the process waits, so read `stdout` and `stderr` at the same time when both can be large. With a terminal, everything arrives on `stdout`.

`exec` returns all the output at once. `max_output_bytes` limits it, and `stdout_truncated` and `stderr_truncated` say whether something was dropped.

## Errors

Every error of the package is a `NestletError`:

| Class | Meaning |
| --- | --- |
| `ConfigError` | An argument was refused before anything was sent. `field` names it. Also a `ValueError`. |
| `OperationError` | The host refused or failed the operation. It has `operation`, `kind`, `reason` and `metadata`. |
| `EngineError` | The embedded engine cannot start: the platform, `/dev/kvm` or the installed files. |
| `UnsupportedHostError` | What answered on the socket does not serve machines. |
| `ProtocolError` | The host sent a reply this version cannot read. |

```python
import asyncio

import nestlet
from nestlet import ErrorKind, OperationError


async def main() -> None:
    async with nestlet.connect() as client:
        try:
            await client.volumes.open("data")
        except OperationError as error:
            if error.kind != ErrorKind.NOT_FOUND:
                raise
            await client.volumes.create("data")


asyncio.run(main())
```

Messages leave out the text the host wrote, which can name private paths. The embedded engine prints its own diagnostics to the program's standard error, in lines that start with `nestletd:`.

## Snapshots

`await machine.snapshot("ready")` saves the disk of a machine under a name, and `client.machines.start(snapshot="ready")` boots a new machine from it, in this program or a later one. The snapshot stays until `client.snapshots.remove("ready")`. It can contain any credential the disk held.

`snapshot(name, memory=True)` also saves the memory, for machines started from a system disk. That kind lasts as long as the engine, and `client.machines.restore(name)` continues it.

`client.disks.import_file(path, id=..., role=...)` copies a QCOW2 file into the embedded engine as a system disk. The file must hold a bootable system with the Nestlet guest agent.

## What stays on disk

The embedded engine keeps images and disk snapshots in `~/.local/state/nestlet/sdk`, or in `$XDG_STATE_HOME/nestlet/sdk` when that is set. `connect(data_dir=...)` or the variable `NESTLET_DATA_DIR` choose another directory, on a local disk. Several programs can use the same one at once.

Images may take 20 GiB. Above that, the engine deletes pulled images, least recently used first; `connect(image_cache_limit_mib=...)` changes the limit. Images you loaded or tagged, and those a snapshot needs, are not deleted.

To free everything, delete the directory while no program uses it.

## External hosts

To use a running `nestletd`, name its Unix socket, or set `NESTLET_SOCKET` to it:

```python
import asyncio

import nestlet
from nestlet import Image


async def main() -> None:
    async with nestlet.connect(socket_path="/run/nestlet/host.sock") as client:
        print((await client.capabilities()).build)
        base = await client.images.pull("python")
        plan = Image.base(base).workdir("/app").copy("app.py", "/app").run("python -V > built")
        image = await client.images.build(plan, context=".", tag="app:1")
        async with client.machines.start(image=image) as machine:
            result = await machine.exec(["python", "/app/app.py"])
            print(result.stdout.decode())


asyncio.run(main())
```

The client uses a host only when you name one. It does not look for a socket, and it does not turn to one when the engine fails. Closing the client leaves the host running.

Some operations depend on where the client is connected. Ask `capabilities()` before relying on one:

- Image builds and `commit` need a host configured for them (`build` in the repository's `docs/machines/README.md`). The embedded engine offers neither and refuses with the kind `unsupported-capability`. A build starts from an image the host already has, so pull it first. Its steps have no network unless `network` names one of `capabilities().build_networks`.
- Machines started with `detached=True` or `lease=True` outlive the client, so the embedded engine refuses `detached`.
- `disks.import_file` works only with the embedded engine.

The messages of the protocol are in `nestlet.machines.v1`, for a call the client does not cover. Whoever sends them handles owner streams, request IDs and cleanup.

## Development

| Path | Contents |
| --- | --- |
| `src/nestlet/*.py` | The hand-written client |
| `src/nestlet/_facade` | Reply models and the table of error reasons, generated by `crates/nestlet-codegen` (`lang=python`) |
| `src/nestlet/machines`, `src/nestlet/options_pb2.py` | Protocol messages, generated by `grpcio-tools` |
| `src/nestlet/_engine_pin.py` | The engine this version accepts, written by `release:prepare sdk` |
| `conformance` | The runner of the scenarios in `api/conformance` |

The commands need [uv](https://docs.astral.sh/uv/). `UV_PYTHON=3.11` selects another interpreter.

| Command | What it does |
| --- | --- |
| `make generate` | Rewrites the generated files |
| `make check-generated` | Fails when one of them is stale, and names it |
| `make test` | Unit tests. With the engine installed and `NESTLET_TEST_IMAGE=alpine`, also starts machines |
| `make conformance-fake` | Runs the conformance scenarios on a `nestletd` with a stand-in for QEMU |
| `make verify` | `ruff`, `mypy`, the tests, `check-generated` and `conformance-fake` |
| `make conformance-engine` | Runs the scenarios on the embedded engine; needs KVM |
| `make conformance-real` | Runs them on a real `nestletd`; needs KVM and the variables listed in `sdks/go/README.md`, "Real host" |

`generate` and `check-generated` use `PROTOC`, or `protoc` on `PATH`, and either `cargo` or a built `nestlet-codegen` named by `NESTLET_CODEGEN`. `conformance-fake` uses `NESTLET_HOST_BIN`, or `target/debug/nestletd`.

A checkout has no engine. Put one in place with `bun scripts/engine/embed-python.ts --dev ENGINE_DIR LIBRARY`, from the root of the repository. It rewrites `_engine_pin.py` for that engine; do not commit that change.
