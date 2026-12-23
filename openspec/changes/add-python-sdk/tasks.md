# Tasks

## 1. Package and generated code

- [x] 1.1 Create `sdks/python` with `pyproject.toml` (`requires-python >= 3.11`, `protobuf>=6.33.5,<8`, `grpcio>=1.76`, `googleapis-common-protos`), `uv.lock`, `py.typed` and a `Makefile`; carry over the metadata of the npm package without adding a licence claim. Add `uv` by checksum to `scripts/ci/tools.ts`. Verify `uv sync --locked` and `uv build --wheel` on Python 3.11 and 3.14.
- [x] 1.2 Generate the wire modules with `grpcio-tools==1.76.0` into `src/nestlet` (`make generate`) and commit them. Verify that they import without warnings on `protobuf` 6.33.5 and the newest 7.x.
- [x] 1.3 Add `lang=python` to `crates/nestlet-codegen` (`src/python/`, the `LANGUAGES` table, its README): frozen dataclasses with converters and the reason table in `src/nestlet/_facade`. Verify with goldens in `tests/golden/python`, the rigs fixture and a `committed_python_output_is_current` test.
- [x] 1.4 Implement `make check-generated` for both outputs. Verify that editing any generated file makes it fail and name the file.

## 2. Transports

- [x] 2.1 Declare the C ABI in `_native.py`: hash and load the pinned library through one descriptor, refuse another ABI version, and copy then free buffers and statuses. Verify with tests that compare the declared functions with `nestlet.h`, and that load a corrupt library and one of another ABI version.
- [x] 2.2 Implement the embedded transport on `asyncio`: the four call modes over `add_reader` and `add_writer`, load, open and close in threads, cancel and free on the loop, and refusal after `fork`. Verify with tests for cancellation, repeated and concurrent close, a forked child on Python 3.11, and a heartbeat that keeps running during a start.
- [x] 2.3 Implement the external transport with `grpc.aio` over a Unix socket, with the connection checks of the TypeScript SDK and `ErrorInfo` read from `grpc-status-details-bin`. Verify against the fake host that both transports return the same reason and metadata for one failure, and that embedded use never imports `grpc`.
- [x] 2.4 Implement host selection: `connect` arguments, `NESTLET_SOCKET`, `NESTLET_DATA_DIR`, and refusal of contradictory choices. Verify each scenario of "Host selection" and that an unused client creates no file or connection.

## 3. Public API

- [x] 3.1 Implement the error classes, reference checks and size parser. Verify the reason, kind and metadata of a host failure, that host diagnostics stay out of messages except where the TypeScript SDK exposes them, and the size units of `sdks/typescript/src/machine/size.ts`.
- [x] 3.2 Implement `connect`, the machine lifecycle and `Machine.start`: start from image, system disk or snapshot; exec, stop, restart, destroy, seal, abandon; the owner stream, network observations, forwards, observers, leases and workloads. Verify the scenarios of "Scoped ownership" and "Cancellation and timeouts", including an exit whose block and release both fail.
- [x] 3.3 Implement interactive processes with bounded output, input, resize and exit. Verify the scenarios of "Interactive processes", with output larger than the bound.
- [x] 3.4 Implement files, volumes, snapshots, fork, restore and system-disk import. Verify an upload whose source changes size, a detached machine refused in embedded mode, and an import refused on an external host.
- [x] 3.5 Implement images and builds: pull, load, save, list, inspect, tag, remove, prune, commit, `Image.base(...)` plans and Dockerfile builds with their contexts and ignore rules. Verify the context walk against the cases the Go SDK tests.
- [x] 3.6 Write `sdks/python/README.md` with installation, both first examples, ownership, cancellation, errors, processes, external hosts and platform limits. Verify by running its examples on a KVM machine, and `mypy --strict` over them and the package.

## 4. Conformance

- [x] 4.1 Write the runner in `sdks/python/conformance` using only the public API: value forms, matchers, operation table, skip rules, faults and reports. Verify that `make conformance-fake` passes and lists the same `(id, status, cause)` as the Go run.
- [x] 4.2 Run the embedded suite on Linux x86-64 with KVM, an empty `PATH` and no daemon, and the real external suite on the rig. Commit the reports the other SDKs commit, and compare every skip and failure with Go and TypeScript on the same engine.
- [x] 4.3 Kill a program with `SIGKILL` during a start and during a process. Verify that no QEMU or helper remains and that the next client opens the same data directory.

## 5. Checks and documentation of the repository

- [x] 5.1 Implement `make verify` (`ruff`, `mypy --strict`, `unittest`, generated output, fake conformance), and add it to `scripts/check`, a `python` job in `verify.yml` on Python 3.11 and 3.14, and the `full` job. Verify that the job passes on a pull request and that `bun test` in `scripts` passes.
- [x] 5.2 Add Python to `sdks/README.md`, `sdks/ADDING_A_LANGUAGE.md`, `docs/machines/README.md`, the versioning section of `docs/development/README.md` and the status line of `README.md`. Verify the links and that no text still says "both SDKs" where it means all three.

## 6. Release

- [x] 6.1 In `guest-assets.yml`, build `nestlet-ffi` beside the addon for glibc 2.28 and publish `nestlet-ffi-<version>-x86_64-linux.so` with checksum and attestation; fail when a symbol needs a newer glibc. Verify with a manual run of the workflow on the branch.
- [x] 6.2 Add a script that turns the plain wheel, the attested engine and the library into the Linux wheel, and that verifies both: digests, notices, ABI version, 90 MB limit, offline installation, and the wheel chosen for glibc, musl and macOS. Verify it on the current engine and with a tampered file.
- [x] 6.3 Extend `release:prepare sdk` with the Python version, lock and engine pin. Verify the refusals for a version that is not greater and for a host release without the library, with the tree left unchanged.
- [x] 6.4 Extend `release:check-sdk` with `griffe check`. Verify a removed function, an added one and a base without `sdks/python`.
- [x] 6.5 Extend `sdk-release.yml`: equal versions, PyPI in the used-version guard, the Python gates, publication to PyPI by trusted publishing before npm, the `sdks/python/v<version>` tag, and the wait for PyPI. Pin new actions by commit. Verify with a `dry-run` from the branch's checks, and record what only a real release can prove.

## Workflow follow-up

- Archive `persistent-snapshots` before this change: its text for "SDKs use version-matched embedded artifacts" is the base of this delta.
- The owner registers `sdk-release.yml` as trusted publisher of `nestlet` on PyPI, and publishes a host release that carries the library, before the first Python release.
- Until a host release carries the library, `release:prepare sdk` and `sdk-release`, a dry run included, stop for the three SDKs at the missing `nestlet-ffi` file.
- Only a real release can prove: the checksum and attestation of the published library, the download in `release:prepare sdk` after its refusals, the upload through PyPI's trusted publishing, the `sdks/python/v<version>` tag, and the wait for PyPI.
- When archiving, add Python and PyPI to the Purpose of `openspec/specs/sdk-releases/spec.md`.
