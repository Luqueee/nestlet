# Proposal

## Why

Python programs, which include most agent and data tooling, cannot use Nestlet without shelling out to the CLI or writing a gRPC client by hand. The versioned C ABI, the model generator and the language-neutral conformance scenarios already exist to make a third SDK cheap, and since SDK 0.8.0 the ABI carries the data directory and cache limit, so a Python SDK can start from a settled contract.

## What Changes

- Add a Python SDK in `sdks/python`, published on PyPI as `nestlet`, for Python 3.11 and later. It runs the embedded engine by default, exactly as the TypeScript and Go SDKs do, and connects to an external host only when the caller selects one.
- Its API is asynchronous (`asyncio`) and typed: `async with Machine.start(image="python") as machine`, or `nestlet.connect()` for a client that several machines share. It covers every operation the shared conformance scenarios exercise.
- `pip install nestlet` on Linux x86-64 with glibc 2.28 or later brings the engine with it. Everywhere else the same command installs the package without an engine, usable with an external host.
- The generator learns Python: models, converters and the error-reason table come from the API description, like the other two languages.
- Host releases also publish the C-compatible runtime library, which only the Go SDK links today and which Python loads.
- SDK releases publish npm, PyPI and the tags together, at one version, and the API check that guards the version covers Python.

Out of scope: a synchronous API, a Python page on the documentation site (it covers only TypeScript today), and embedded execution on any platform other than Linux x86-64.

## Capabilities

### New Capabilities

- `python-sdk`: what a Python program can rely on: installation, asynchronous machine lifecycle, cancellation, processes, errors and host selection.

### Modified Capabilities

- `sdk-embedded-runtime`: the in-process runtime, the shared native contract and the safe bindings requirements name Python beside TypeScript and Go.
- `sdk-bundled-engine`: Python resolves its engine from the installed package.
- `sdk-conformance`: real, fake and embedded runs are required of every SDK instead of "both".
- `sdk-releases`: publication, version checks, preparation, waiting and API comparison include PyPI and Python.

`sdk-generation` and `sdk-layout` already state language-neutral rules that Python follows as written.

## Impact

- New: `sdks/python`, a `python` target in `crates/nestlet-codegen`, a `python` job in `verify.yml`.
- Changed: `guest-assets.yml`, `sdk-release.yml`, `scripts/release`, `scripts/ci/tools.ts`, `scripts/check`, `sdks/README.md`, `docs/machines`, `docs/development`.
- New runtime dependencies of the Python package: `protobuf`, `grpcio`, `googleapis-common-protos`. No new dependency in Rust, TypeScript or Go.
- No change to the Rust runtime, the C ABI, the gRPC API, or the TypeScript and Go public APIs.
- The owner must register the PyPI trusted publisher by hand, and a host release that carries the runtime library must exist before the first Python release.
- Depends on `persistent-snapshots` being archived first: both changes edit the same `sdk-bundled-engine` requirement, and this delta starts from its text.
