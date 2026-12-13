## 1. Builder environment

- [x] 1.1 Check whether the image already pinned by the `control` recipe has a static libc and gcc; record the result and choose that image or a Debian image fixed by digest.
- [x] 1.2 Change `fixtures/guest/build.sh` so the `/init` compile and the initramfs assembly run in the chosen container; keep the kernel build, its pinned hash and the reproducible timestamps unchanged.
- [x] 1.3 Write the builder digest and tool versions into `tool-versions.txt` and `SHA256SUMS` handling as today.

## 2. Portability check

- [x] 2.1 Add the baseline-CPU boot check to the build, measure its time under TCG, and require `NESTLET_READY_V1`.
- [x] 2.2 Show it fails on the AVX-512 `/init` built from the original host toolchain (keep that binary's digest as the negative case) and passes on the rebuilt one.

## 3. Consumers and documentation

- [x] 3.1 Find every place that pins or assumes the readiness `initramfs.cpio.gz` digest and update it.
- [x] 3.2 Update the fixture README and `docs/development/README.md`: the container prerequisite, the pinned inputs, and what the portability check does and does not show.

## 4. Verification

- [x] 4.1 Rebuild the fixture, confirm the kernel and disk hashes are unchanged, and run `scripts/test-verify.sh`, `scripts/verify.sh local` and strict OpenSpec validation.
- [x] 4.2 Boot the rebuilt fixture on a CPU without AVX-512 and report the hardware, runs and timings; if no such host is available, say so instead of claiming portability.
