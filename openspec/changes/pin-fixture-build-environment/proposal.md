## Why

`fixtures/guest/build.sh` compiles the guest `/init` with whatever `gcc` and static libc the build host has. On a build host whose libc targets `x86-64-v4`, the resulting `/init` executes AVX-512 instructions unconditionally. It panicked the guest (`invalid opcode`, `Attempted to kill init`) on an i5-10500T, which has no AVX-512, while it booted on the AVX-512 machine that built it. Every earlier real-guest run used that one host, so nothing caught it. The `control` recipe already avoids this class of problem by building in a builder image fixed by digest; the `readiness` recipe does not.

## What Changes

- Compile the `readiness` fixture's `/init` inside the builder image that the `control` recipe already fixes by digest, and record that digest and the tool versions in the fixture output. The initramfs is still packed on the host (cpio and gzip are deterministic given the same inputs).
- Add a portability check that boots the built fixture on a baseline x86-64 CPU model, so a host-dependent `/init` fails at build time instead of on a runner.
- Update the fixture README and `docs/development` to state the new prerequisite (a container runtime for the build step) and which fixture bytes stay pinned.
- Keep the kernel build and its pinned hash unchanged; the kernel booted on both CPUs.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `repository-verification`: real-guest fixtures are built reproducibly in a fixed environment and checked for CPU portability.

## Impact

`crates/nestlet-runtime/tests/fixtures/guest/` (`build.sh`, README), `docs/development/README.md`, and possibly the pin table in `scripts/real-vm-tests.sh`. No runtime, protocol or client change. Building the fixture newly requires Docker or an equivalent container runtime, which the `control` recipe already requires.
