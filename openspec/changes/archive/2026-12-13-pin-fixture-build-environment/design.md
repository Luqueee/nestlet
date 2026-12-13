## Context

Observed, not assumed: the `/init` built by `build.sh` on the maintainer's machine contains EVEX/AVX-512 stores on its startup path (`vmovdqu8 %zmm0,(%rsp)` at the faulting address `0x42bebd`) and panicked a guest on a CPU without AVX-512. Rebuilt with `gcc -static -Os` from `debian:trixie-slim` (gcc 14.2.0, glibc 2.41), the same kernel and disk booted five times in a row (1.82 to 1.87 s to `NESTLET_READY_V1`) under nested KVM on that CPU. The cause in the original build is inferred (a libc built for a newer baseline), not proven. The kernel, built by the same host gcc, was unaffected.

The `control` recipe already runs in `catthehacker/ubuntu@sha256:a17ca1ab…eaa9` with downloaded inputs verified by hash.

## Decisions

- **Build `/init` in a digest-pinned container.** The digest fixes the compiler, linker and static libc, which is what `/init` actually inherits. Reuse the image the `control` recipe already pins. Checked: it is Ubuntu 26.04 with gcc 15.2.0, glibc 2.43 and `libc.a`, and its `/init` compiles identically twice and boots on `qemu64`. Only the compile step runs in the container (`--network none`); cpio and gzip packing stays on the host.
- **Leave the kernel build as is.** Its hash is already pinned and it booted on both CPUs. Moving it into the container would risk changing a pinned hash for no observed gain.
- **Portability check by booting on a baseline CPU model.** Boot the built fixture with the `qemu64` CPU model (the most basic one QEMU offers) under TCG, which needs no KVM and so can run on any build host. Measured: about 1.6 s locally. It runs inside the build, not as a separate CI job. Require `NESTLET_READY_V1`. This tests the property that failed, rather than scanning for instructions: a static glibc legitimately contains AVX-512 variants selected at run time, so counting `zmm` instructions gives false alarms (the rebuilt `/init` still has about 1,976).
- **Record provenance.** Write the image digest and tool versions into `tool-versions.txt`, as the current script already does for host tools.

## Alternatives considered

- Detect a non-baseline host libc in `build.sh`: unreliable, because correct and incorrect binaries both contain AVX-512 code.
- Compile with `-march=x86-64`: does not change the libc objects linked in statically, so it would not have fixed this.
- Switch to musl or Zig: a new toolchain for a 88-line program, with its own pinning question, and diverges from the `control` convention.

## Risks and open questions

- The pinned `initramfs.cpio.gz` of the readiness fixture is not pinned in the docs today; the new one will differ. Any consumer that hard-codes the old digest must be found and updated.
- The portability check is part of the fixture build, which the pull-request CI does not run; nothing in CI exercises it yet.
- A container runtime becomes a prerequisite of the readiness build; hosts without one cannot rebuild the fixture.
- The pinned image is third-party, and the reproducibility of its `apt`-installed packages depends on how it is pinned.
