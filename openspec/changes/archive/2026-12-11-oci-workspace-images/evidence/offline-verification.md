# Offline OCI workspace verification

Recorded on 2026-12-11. Host: Linux 7.3.8-1-cachyos x86-64 with KVM, QEMU and
qemu-img 11.1.4, Rust 1.99.1. No registry, internet access or image
ENTRYPOINT/CMD was used. These results show the behavior below on this host
only; they are not a security approval, a platform-support claim, a statement
about service readiness or evidence of registry support.

## Inputs

| Input | Provenance |
| --- | --- |
| OCI fixture | `tests/fixtures/oci` built in the pinned builder image (see its README); two runs produced identical `SHA256SUMS`, `index.json` `e0648c2b87111f0826ed4ddcc458fbd4de51013db62c0ccb56af2a80c851a2d3` |
| Controlled guest and agent | Built twice with the pinned recipe in `tests/fixtures/control/README.md`; agent `95d3cdaf108463f9b6a3dab6beed99a258be1ea2b2ae629f7ef79facba4a9acb`, initramfs `13c0fb1a5268137fd3417e7c2416947c6bac12703a88332646e805378d40b238` |
| Preparation helper | `nestlet-oci-prepare`, static release build from this tree |

The four real-QEMU tests below were run with the pinned agent and initramfs
(two identical builds, hashes above) and the OCI fixture built in the pinned
builder (`index.json` hash above). Only `nestlet-oci-prepare` was a host-built
static release binary from this tree.

## Commands and results

| Command | Result |
| --- | --- |
| `cargo test -p nestlet-runtime --test real_qemu -- --ignored real_qemu_workspace_exec real_qemu_workspace_network_offline real_qemu_guest_oci_preparation real_qemu_workspace_disk` | 4 passed |
| `bash tests/fixtures/control/test-default-dns.sh real_qemu_workspace_default_dns` | 1 passed |
| `unshare -Ur cargo test -p nestlet-runtime --test oci -- --ignored` | 2 passed (real fixture verification and materialization) |
| `cargo test -p nestlet-runtime --test oci --lib` | 53 library tests and 25 integration tests passed (2 ignored, run above) |
| `bash scripts/test-verify.sh && bash scripts/verify.sh local` | passed: formatting, compilation, Clippy, tests, dependency bans, OpenSpec validation, architecture policy |

`real_qemu_guest_oci_preparation` exercises, with the offline fixture and
real guests: guest verification and materialization; configured file-size and
metadata limits that publish nothing; a corrupted layer digest; cache reuse
with the preparation VM and `mkfs.ext4` unavailable; a stricter extraction
limit not reusing an entry; two simultaneous workspaces on one cached disk
with writable isolation and unchanged cache, layout and base hashes; the image
`Env`, `WorkingDir` and `User` defaults, and request overrides; streamed
stdout; a guest listener reached through a host forward; guest outbound access
to a host listener; the whiteout; confirmation that the ENTRYPOINT/CMD sentinel
never exists; stopping one instance while the other keeps running; released
forward ports and removed instance directories.

## Coverage by task

| Task | Evidence |
| --- | --- |
| 2.3, 2.4 | `tests/oci.rs`: layered results, whiteouts and opaque directories, link chains and escape rejection, unsafe records and paths, PAX/GNU extensions, zstd frames and window, aggregate limits, concurrent no-replace materialization, digest/trailing-data checks, malformed, missing and incompatible inputs, symlinked blobs, every configured limit with no published partial result, and `documented_default_limits_are_stable` for every default |
| 4.2 | Image defaults and overrides, ENTRYPOINT/CMD absence, stdout and stop in the real test above; invalid context, binary-safe stdout/stderr, stop and signal exit in `real_qemu_workspace_exec`; confirmed and uncertain starts and the v2 acknowledgement in `tests/unit/process.rs` |
| 5.1 | `real_qemu_guest_oci_preparation`, which fails when its fixtures or KVM are missing |
| 5.2 | `tests/oci.rs`, `tests/unit/oci_cache.rs`, and the real-path failure, limit, corruption and cleanup checks in `real_qemu_guest_oci_preparation` |

## Remaining limitations

- Only Linux x86-64 with QEMU/KVM was exercised.
- Nestlet runs one explicit command per request. It has no service definition,
  supervision or readiness probe, and no PID namespace.
- The cache has no eviction; its integrity checks detect corruption, not a
  writer who can replace both a disk and its record.
- The image fixture is small. Larger real images were exercised separately by
  ad hoc, unrecorded probes and are not part of the repository's tests.
