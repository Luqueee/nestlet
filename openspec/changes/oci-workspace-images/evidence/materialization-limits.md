# OCI layer limits and links: follow-up

## Conclusion

Neither stock umoci 0.6.0 CLI nor Rust `tar` 0.4.46 has been shown to enforce the proposed complete Nestlet contract. Umoci has OCI layering and stream/digest verification, but the inspected CLI offers no explicit limits for expanded bytes, entry count or entry size, and its link/path handling does not by itself implement the spec's reject-unsafe-input policy. Rust exposes a streaming interface where counters can be inserted, but generic `tar` is not an OCI layer applier; whiteouts, safe links, metadata and concurrent mutation need additional design. A later benign numeric API probe is recorded below; no adversarial test was run. Prior benign results are explicitly identified below.

Prevalidation then stock unpack can be sound **only conditionally**: the unpacker must consume precisely the bytes validated, under a threat model that also excludes concurrent staging modification, and validator/unpacker must agree on every accepted encoding and interpretation. Checking a caller path and reopening it does not meet that condition. A private copy alone does not establish immutability against a same-UID writer. Even with stable bytes this approach decompresses twice when umoci consumes the original compressed layers. A bounded one-decompression streaming layer applier is theoretically possible; no evaluated stock CLI exposes all the necessary hooks, and it remains unimplemented and unverified. Neither approach is approval of a security boundary or protocol change.

## Provenance and method

Read Nestlet `AGENTS.md`, README, `openspec/changes/oci-workspace-images/{design.md,specs/oci-workspaces/spec.md,evidence/tool-evaluation.md,evidence/guest-spike.md}`. Investigated sources and APIs, not attacks. Host is Linux x86-64; no VM, Docker socket or elevated privileges were used, and the experiment did not change the repository. The numeric probe below ran as a local process. Previous evaluation is a separate historical run, not new proof.

Downloaded upstream archive `https://github.com/opencontainers/umoci/archive/1c44d6f2f9e4b50f5d2a99463f540acf9915dd47.tar.gz` into a private scratch directory; SHA-256 `123c69636d77b52b27ab589eeb2a29cdc21c8a65a9ff9c288e10d008a33733b6`. This records bytes, not independent source authentication. The previously extracted binary reported `0.6.0~git1c44d6f2f9e4b50f5d2a99463f540acf9915dd47`, Go 1.26.2; the matching commit identifier is provenance evidence, not proof the binary was built from this archive. Source `oci/layer/unpack.go` SHA-256 `a32971cf5ea2191d210fdee7e9468158a9ceaf6b481f2969ab1abf9f4b2c9ed9`; `oci/layer/tar_extract.go` `4d62a2bef4557698249229592ddefec7171a4a40d6e7459aa275aa9cdf1f6901`. Cached Rust crate sources: `tar` 0.4.46, `flate2` 1.1.11, `oci-client` 0.18.0, `oci-spec` 0.10.0. Rust `tar/src/archive.rs` SHA-256 `9f6bf8eb354d302cb24eea61213c44b34595121d52438d7250706c2392902294`, `src/entry.rs` `b71f12aeb65903d8d3847756d56642b904d7b801946b7e756e948405c5343f15`.

Reproduce source inspection, using a fresh owned directory `D=$(mktemp -d); chmod 700 "$D"`:

```sh
curl -fsSL --max-time 40 https://github.com/opencontainers/umoci/archive/1c44d6f2f9e4b50f5d2a99463f540acf9915dd47.tar.gz -o "$D/umoci.tar.gz"
sha256sum "$D/umoci.tar.gz"
tar -xzf "$D/umoci.tar.gz" -C "$D"
U="$D/umoci-1c44d6f2f9e4b50f5d2a99463f540acf9915dd47"
rg -n 'UnpackLayer|UnpackEntry|GetVerifiedBlob|DiffID|SecureJoinVFS|TypeLink|TypeSymlink|TypeFifo' "$U/oci" -g '*.go'
T="$HOME/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/tar-0.4.46"
rg -n 'read_all|pax_extensions|unpack_in|validate_inside_dst|sparse' "$T/src"
# Remove only this newly created $D after inspection.
```

Source links: [umoci unpack](https://github.com/opencontainers/umoci/blob/1c44d6f2f9e4b50f5d2a99463f540acf9915dd47/oci/layer/unpack.go), [umoci extraction](https://github.com/opencontainers/umoci/blob/1c44d6f2f9e4b50f5d2a99463f540acf9915dd47/oci/layer/tar_extract.go), [verified reader](https://github.com/opencontainers/umoci/blob/1c44d6f2f9e4b50f5d2a99463f540acf9915dd47/pkg/hardening/verified_reader.go), [tar 0.4.46 source](https://docs.rs/crate/tar/0.4.46/source/src/), [flate2 1.1.11 gzip API](https://docs.rs/flate2/1.1.11/flate2/read/struct.MultiGzDecoder.html).

## What the sources establish

### umoci 0.6.0

* `oci/casext/verified_blob.go:36-81` rejects negative descriptor sizes and wraps blobs in `VerifiedReadCloser`; `pkg/hardening/verified_reader.go:98-165,184-210` counts the descriptor-declared size, checks digest and probes one extra byte. This validates declared versus actual compressed blob size, **not an independent configured maximum**: an untrusted descriptor can declare a large size. Verification needs complete consumption and checked errors. Existing prior evidence actually observed mismatch rejection on one 219-byte gzip and a missing blob; it did not measure limits.
* `oci/layer/unpack.go:55-77,229-327`: each layer becomes a decompressor reader, the decompressed bytes are teed to a diffID hasher and `tar.Reader` is iterated to `TarExtractor.UnpackEntry`. It drains trailing decompressed bytes and remaining compressed data and compares diffID **after extraction**. Source says a failed `UnpackLayer` leaves undefined state and is not atomic. Therefore use only private disposable staging and publish only after all verification succeeds. This streaming pipeline itself is not a configurable expanded-byte cap, nor proof that source was validated before it touched staging.
* `UnpackLayer` has no parameter for per-entry count or size, and invokes extraction per header. `UnpackOptions`/CLI help assessed in previous evidence did not expose requested limits. `AfterLayerUnpack` occurs only after a whole layer, too late to stop layer resource consumption. This is absence in the inspected paths/interfaces, not proof that no possible external mechanism exists.
* `tar_extract.go:558-585,804-887`: cleans path, resolves parent with `SecureJoinVFS`, scopes hardlink's parent similarly, but stores symlink target via `Symlink` as given; forward hardlinks can fail as source notes. Device nodes and FIFOs are handled, not uniformly rejected; rootless partial mode substitutes an empty file for device nodes, while FIFOs take the mknod path. Whiteouts are implemented (`:316-396`), with tracked state and a walk. Source-level containment mechanisms are not equivalent to the spec's required rejection of unsafe names/links or proof of race safety; resolving a path then operating on it is not shown to protect against concurrent tree substitution. An absolute guest symlink can be meaningful inside a guest but can point outside staging if followed on the host: policy must define reject versus guest-root semantics and all consumers.
* Source performs pathname sanitation (`CleanPath`) rather than establishing that an unsafe original path causes failure. `SecureJoinVFS` resolution and link normalization semantics require exact policy review, particularly across layers and whiteouts. Prior fixture proved only one relative symlink and basic whiteout behavior.

### Rust components

* `tar::Archive::entries` plus per-entry inspection enables counting observed logical entries and inspecting `Entry::size`/type, but `Archive::unpack` itself does not provide contract counters or OCI whiteouts. Previous evaluation actually unpacked two benign layers and saw both old file and whiteout marker remain. `Entry::unpack_in` returns `Ok(false)` for `..` and strips roots/prefixes (`entry.rs:382-439`); `Archive::_unpack` calls it without checking that boolean (`archive.rs:236-255`). Thus generic `unpack` success is not a reject-invalid-input policy. It defers directories in a `Vec`, also relevant to memory accounting.
* `tar` crate-level documentation explicitly excludes concurrent destination mutation and warns path checks can race. `entry.rs:510-570` validates hardlink source by path/canonicalization; symlinks are stored. This is best-effort containment, not complete OCI-safe link semantics or approval. `Entry::unpack` directly to a supplied path is a different API and lacks `unpack_in` safeguards.
* `archive.rs:393-450` reads GNU long name/link and PAX extension bodies into vectors before yielding a logical entry. A counter applied only after `entries().next()` cannot bound those allocations or count all physical metadata headers. `archive.rs:336-360` applies PAX size to the yielded entry; `:453+` handles GNU sparse data. Limits must explicitly include metadata records, names and expanded logical sparse size, not rely on only the base header or sum of normal payloads. Validate parser behavior and allowed variants, and include memory/CPU caps; counting expanded stream bytes alone need not bound logical sparse output.
* `flate2` has single-member `GzDecoder` and `MultiGzDecoder`; single-member read decoder may read ahead. Choose explicit format/member/trailing-byte policy and count input at the underlying reader and all expanded bytes, including data after tar end if permitted. OCI media types include other compression: uncompressed/gzip/zstd must be explicitly supported with corresponding decoder limits or rejected. No zstd Rust crate was evaluated here. `oci-spec` is metadata types and `oci-client` registry-oriented; neither evidence establishes local layer application.

## Defining and enforcing limits

The spec does not fix values or precise accounting. Decide all limits before accepting input; enforce with checked arithmetic and a distinct error rather than presenting a limit-hit as clean EOF. At least:

1. Per-blob **actual compressed bytes** (including headers/trailers) and aggregate per image; constrain manifest/config/index sizes and layer count too. Descriptor sizes/digests are validated, but declared size is not a trusted budget. Account for embedded descriptor data and bytes copied into staging.
2. Per-layer and aggregate **actual decompressed stream bytes**, including TAR headers, padding, metadata and permitted trailing data; read through decoder EOF and check its error and diffID. Reject unsupported media, incomplete or unexpected trailing data under an explicit format policy. Per-entry and aggregate extracted logical bytes (including sparse expanded sizes) are separate from archive-stream totals.
3. Count both logical entries and resource-relevant raw headers/extensions; cap each entry size, path/link length, PAX/xattr metadata bytes, nesting/depth and total metadata allocations, and number/size of filesystem objects/inodes, including implicitly created parents, whiteouts and hardlinks. Define duplicates, replacements, deleted/recreated paths and cross-layer cumulative accounting: final tree size alone understates work.
4. Disk quota for *all* temporary copies and staging, actual blocks and inode usage; time/CPU and memory bounds and cancellation/owned cleanup are separate. A per-file `RLIMIT_FSIZE` is not an aggregate compressed/expanded/entry counter; filesystem quotas and process limits can supplement but do not implement semantics. Decompressor buffering may do some work before a reader reports a cap, so specify practical overshoot and fail closed. No tested values or demonstrated enforcement exist here.

## Alternatives, modification race and tradeoffs

| Approach | What it can provide | Gap/cost |
|---|---|---|
| Prevalidate original path, then `umoci unpack` that path | Familiar tool; theoretically validate limits first | Not sound with concurrent replacement/in-place mutation; tar/parser disagreement; decompression twice; arbitrary staging mutation still separate. Open file descriptor alone stops pathname replacement for that file but not in-place writes, nor does it ensure umoci reopens that same FD. |
| Snapshot to genuinely immutable private content, prevalidate then umoci | Can make two passes over the same bytes **if** OS-backed immutability and ownership of every selected descriptor/blob are established; fail on anything mismatch/ambiguous | Private directory/mode/read-only bind or hardlink alone is not proof against same-UID mutation, writable aliases or concurrent writers. Need copy to exclusive storage, coherent manifest/blob snapshot, hash/size verification, actual immutability or enforceable exclusion for the entire use; `umoci` path reopening must hit that exact snapshot. Even a sealed Linux memfd would need a way to present all immutable objects and metadata to this path-based CLI, not shown. Different parsers can disagree on PAX, sparse, multi-member compression, trailing data and link/whiteout interpretation. Validate strict intersection or use identical semantics, and cover extraction containment independently. Two decompressions, bounded time/disk; a quota and staging cleanup are necessary. |
| Prevalidate, save bounded decompressed tar, then apply those same bytes | Can avoid second decompression if applier consumes these exact immutable tars | Additional disk potentially up to total expanded limit, I/O and lifetime/atomicity requirements. Stock manifest/diffID/media descriptors would have to be transformed consistently if driven through umoci; this changes verified artifact identity/representation and needs a reviewed design, not an asserted drop-in feature. Still parser disagreement and link/whiteout concerns. |
| Integrated streaming materializer | One decompression can meter compressed and expanded streams, validate each header and apply it once in owned staging, hash while draining, then verify all before publication | Source review indicates umoci's Go `UnpackLayer(root, io.Reader, opt)` and `TarExtractor.UnpackEntry` are potential lower-level building blocks, but `UnpackLayer` owns the tar loop and has no entry-limit callback; a custom loop/fork/integration would be needed. It must meter raw metadata before parser allocations, implement required rejection, handle OCI whites/links, and preserve all checks and correct cleanup. Rust has analogous reader/entry primitives but lacks OCI layering and has the PAX/sparse/race caveats above. Go dependency or helper integration adds deployment and maintenance; no implementation or correctness/security proof. |

A streaming solution may write to *private* staging before end-of-stream digest/diffID validation; it can avoid publishing/using the result on error, but whether this satisfies the design phrase “validate each layer before it can affect a reusable result” depends on staging never being reusable or visible until validation. It does not satisfy a stronger interpretation that no unverified input may affect even private staging. This interpretation is a design decision, not an approved change.

Input snapshot and destination are different races: immutable input does not make path-based extraction safe under concurrent staging mutation. Exclusivity must cover all cooperating and same-UID actors, inherited descriptors, hardlink aliases and other processes, or use proven descriptor-relative OS mechanisms and isolation. A content digest detects changed bytes only after they have been consumed; it is not locking, and does not undo earlier host side effects. Hash-based names and chmod are not immutable by themselves. Cross-layer link resolution and whiteout operations must never follow an unsafe host path; validation of each link in isolation is insufficient.

## Portability, dependencies and unknowns

Historical executable evidence is Linux x86-64 only. Umoci source relies on Unix/Linux-specific behavior, namespace/rootless mappings, xattrs and mknod semantics; package binary and privileges vary by target and filesystem. Rust `tar` documents Unix-only ownership/xattr/permissions options and Windows-specific path treatment (`archive.rs:115-155,219-232`); library portability does not imply equivalent filesystem semantics. Host filesystem support for atomic no-replace publication, secure descriptor-relative resolution, symlinks and sparse files requires independent tests per supported host; guest Linux/amd64 selection is independent of host architecture.

Umoci source states Apache-2.0; its `go.mod` declares Go 1.24 and dependencies including `filepath-securejoin` 0.5.0, `klauspost/compress` 1.11.3, `pgzip` 1.2.6 and OCI specs. Rust crate manifests declare `tar` and `flate2` MIT OR Apache-2.0; `flate2` default is Rust backend, `tar` default feature includes xattr. Previous evidence records `oci-client`/`oci-spec` Apache-2.0. These are top-level declarations only: binary build options, all transitive licenses, notices, legal compatibility, source authenticity, advisory database and vulnerability status were not audited. Nestlet has no decided project license/policy. No safety guarantee follows from license or version.

Not established: production threshold values and boundary behavior beyond the benign probe below, multi-format compatibility, link chains/hardlinks and whiteouts under all ordering, special-file rejection, race resistance, malformed input, resource exhaustion, metadata policy, disk quota/cleanup, secure cache publication, deployment platform matrix, or security approval. The separate real-agent follow-up is documented in [real-agent-attachment.md](real-agent-attachment.md). Human review remains mandatory for an actual contract/protocol, security-model or trust-boundary change.

## Follow-up: exact source paths and Rust OCI libraries

The original downloaded umoci scratch was cleaned; a fresh copy of the same archive was downloaded and retained solely for direct inspection at `/tmp/oci-limits-source.xoCeErPE/umoci-1c44d6f2f9e4b50f5d2a99463f540acf9915dd47/`. Archive SHA-256 remains `123c69636d77b52b27ab589eeb2a29cdc21c8a65a9ff9c288e10d008a33733b6`. Rust tar source is `/home/devlabs/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/tar-0.4.46/`; flate2 source is `/home/devlabs/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/flate2-1.1.11/`. The retained, untrusted scratch tree is ephemeral and can be removed by its recipient after use; no processes run there. Three crates.io published source archives were downloaded there for documentation/source inspection, not built or run; their hashes are below and do not independently authenticate provenance. This follow-up corrects the narrow impression that generic tar was the only Rust option considered: existing OCI-specific Rust candidates do exist.

**`oci-zero` 0.3.0** is the most promising *building block* for enforcing limits in one decompression pass, not an already complete filesystem materializer. Source `/tmp/oci-limits-source.xoCeErPE/oci-zero-0.3.0/`, package SHA-256 `63e6c5421d54dcbd29769b1c4bc8fb8ebd544a9468de36a0bf2d93ed64ad73c7`. Its published [docs](https://docs.rs/oci-zero/0.3.0/oci_zero/) explicitly mark it experimental; `Cargo.toml` declares MIT OR Apache-2.0, Rust >=1.75, default `no_std` with caller buffers, optional `gzip-zero`/`zstd-zero`. Compatibility with Nestlet's full dependency graph and all target platforms was not tested.

* `src/layer.rs:240-317` offers `LayerApplier` with `push`/`finish`, streaming verified decoding, archive parsing, then caller `TransactionalLayerSink` callbacks; `finish` calls commit only after decoder and archive finish, and errors cause `abort_layer`. `src/tar.rs:421-491` defines events for entry metadata/data and whiteout/opaque markers, link target and type, and begin/commit/abort. This provides OCI event parsing and digest/diffID verification without writing a parser from scratch, but the **caller must implement** a real transactional filesystem sink, cross-layer whiteout semantics, safe link policy, ownership/metadata, rollback/staging and publication. Transactional behavior depends on that sink's implementation, not just the trait. No included usable production filesystem sink was established.
* Sink callbacks permit logical-entry count, declared size, selected type/link rejection and streamed payload accounting; caller controls fixed path/link/PAX scratch buffer lengths (`src/tar.rs:530-595`) and compressed input chunk size. `VerifiedDecoder` exposes total compressed/decompressed counters and emits decompressed bytes via a fallible callback (`src/layer.rs:375-437`). **Important distinction:** convenience `LayerApplier` owns its decoder and internally routes output straight to the archive, with no public per-output byte-limit hook or decoder getter in inspected API. Sink data callbacks do not see tar headers, padding or all PAX bytes, so they cannot enforce a complete decompressed-stream limit alone. To count all expanded bytes before `Archive::push`, compose `VerifiedDecoder` and `Archive` directly with a fallible metering callback, and explicitly implement begin/abort/finish/commit order, including bytes emitted at decoder `finish`; or modify upstream API. This is a source-based design inference, not an implemented test. Count input actual bytes before feeding decoder; descriptor size is not an independent budget.
* The decoder's byte counters use `+=` in the inspected implementation, not an exposed configurable checked budget. A wrapper with checked accounting and input/output limits is needed before passing work onward. Whiteout callbacks are separate from regular entries, so accounting must count these too; raw metadata/header count is not exposed as such by the logical sink. `Archive::push` returns once it encounters two zero blocks and ignores further archive input; a strict trailing-data policy requires independent handling or upstream change. Decoder and parser limits, link safety, raw-record counting and sparse-format compatibility still need exact source review and bounded benign tests. A small callback buffer is not by itself a CPU, disk, inode or global allocation limit. `zstd-zero` documentation notes caller-sized history and unsupported dictionary/legacy/magicless frames; format compatibility is not established.
* The low-level composition means OCI-specific parsing and whiteout events can be reused, but the crucial safe filesystem applier and its resource and isolation controls remain significant work. No claim that this library by itself meets the spec, supports all OCI images or is secure.

**`ocirender` 0.3.0** is an actual Rust layer merge library: [docs](https://docs.rs/ocirender/0.3.0/ocirender/) describe local OCI layout input, streaming merge, whiteouts and directory/tar/squashfs outputs. Source `/tmp/oci-limits-source.xoCeErPE/ocirender-0.3.0/`; package SHA-256 `c50f3fff0e713ce574b32d990cc8f77cc163f370eb192a342748b8eb01c1d123`. `Cargo.toml` declares Apache-2.0, Rust >=1.88, dependencies including `tar`, `flate2`, `zstd`, `xz2`, `bzip2`, `tokio`. Its public conversion API accepts paths and output specification, not documented per-layer decompressed/entry/file-size limit controls. `src/dir.rs:48-52` applies merged tar through `tar::Archive::unpack`; the earlier tar containment and `Ok(false)` caveats remain relevant. Its docs describe reverse merge with in-memory whiteout/path/hardlink trackers and buffering of some suppressed hardlink content: streaming does not establish bounded RAM. This source/documentation review did not prove absence of all extension mechanisms or assess OCI semantic correctness. It is not shown to meet limits or reject unsafe entries.

**`zlayer-registry` 0.14.3** exposes [LayerUnpacker](https://docs.rs/zlayer-registry/0.14.3/zlayer_registry/unpack/struct.LayerUnpacker.html) with ordered merge, whiteouts and streaming input. Source `/tmp/oci-limits-source.xoCeErPE/zlayer-registry-0.14.3/`; package SHA-256 `6d75a00bed2ef9fb2be223681b6ada85c25ac472352b4be3f6a02ad73e878db0`. It declares Apache-2.0 and Rust >=1.85; dependencies include registry/HTTP plus `tar`, `flate2`, `zstd`. `src/unpack.rs:314-337,582-625` internally selects the decompressor then iterates tar; a wrapped input reader can meter compressed input, but the exposed API has no inspected hook for expanded bytes or entry/file limits before application. Unknown media type falls back to magic sniffing in this path, whereas Nestlet requires rejecting unsupported media. Internal `GzDecoder` is single-member, so gzip member policy requires review. Whiteout modes have different Linux/kernel/rootless requirements. No conclusion of safety, portability or conformance follows.

These are prospective candidates, not a dependency decision. All three are independently downloaded third-party code; transitive license/advisory/source authenticity audits, equivalent OCI and resource-limit tests, race review, ownership semantics and human security review remain open.

## Benign numerical stream-counter probe

A follow-up ran a small offline Rust probe against the real `flate2 1.1.11` `MultiGzDecoder` and `tar 0.4.46` `Archive::entries`, **not** umoci and not a complete OCI applier. It wraps the compressed input and decompressed stream with separate erroring readers, counts regular-file entries and checks `Entry::size()` before draining each payload, then drains the decoder after the tar iterator ends. The owned fixture has two ordinary files, `a` = 3 bytes and `b` = 5 bytes. No file was extracted and no dangerous paths or data were used. This demonstrates instrumentation of actual library streams and entry metadata, not security, automatic built-in limits, OCI whiteout processing or a production solution.

First attempted the more directly OCI-specific `oci-zero 0.3.0` with gzip feature, but `cargo +1.99.1 generate-lockfile --offline` exited 101: `no matching package named gzip-zero found` in the local index/cache. It was not compiled or run. The available cached `tar`/`flate2` combination compiled offline with locked dependencies; therefore this separate, narrower demonstration is explicitly distinguished from the OCI-specific candidate.

The original probe files were `/tmp/oci-limits-source.xoCeErPE/probe/{Cargo.toml,Cargo.lock,src/main.rs}`; `main.rs` SHA-256 `71b425c622ac27927ae21daf0569512d3c2a6e43ecaa4ab5044f464059dc14ad`, lock SHA-256 `7bf7dc0f672a753d290c3edc6b45ee9762c8e81647e70495a596e010307e94f5`. They are scratch, not repository files. The following recipe embeds their exact contents and runs in a new private scratch directory with the exact dependencies available in the local Cargo cache. The historical cache was `$HOME/.cargo` and toolchains were in `$HOME/.rustup`; adjust those paths if the locally provisioned offline cache or toolchains are elsewhere:

```sh
D=$(mktemp -d)
chmod 700 "$D"
mkdir -p "$D/src" "$D/input"
cat > "$D/Cargo.toml" <<'PROBE_MANIFEST'
[package]
name="oci-limits-probe"
version="0.1.0"
edition="2021"
[dependencies]
tar="=0.4.46"
flate2="=1.1.11"
PROBE_MANIFEST
cat > "$D/Cargo.lock" <<'PROBE_LOCK'
# This file is automatically @generated by Cargo.
# It is not intended for manual editing.
version = 4

[[package]]
name = "adler2"
version = "2.0.1"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "320119579fcad9c21884f5c4861d16174d0e06250625266f50fe6898340abefa"

[[package]]
name = "bitflags"
version = "2.13.2"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "3ded4057c258ba199e2d26386d3af3780957ecaee6c4ef4041c6b4b8b97c0b06"

[[package]]
name = "cfg-if"
version = "1.0.5"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "4e7648175b45a9a48536d676f68d918270699102aa8dab5496df06904c914600"

[[package]]
name = "crc32fast"
version = "1.5.6"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "fd9ae8fcb3ea71b0b26338b4ffb13006bb175de8fd07921089a906ce7e5e6945"
dependencies = [
 "cfg-if",
]

[[package]]
name = "errno"
version = "0.3.15"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "e35d6e78f4cebb90e51d543db8fe41528851d6deeef6ef21ebd4bfdc1e784776"
dependencies = [
 "libc",
 "windows-sys",
]

[[package]]
name = "filetime"
version = "0.2.30"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "e1255e7a9f1902190d4c10a75f2f7f495d3d3ce13e9ba26e6c48683a0f4dbed7"
dependencies = [
 "cfg-if",
 "libc",
]

[[package]]
name = "flate2"
version = "1.1.11"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "626d4928326b646e70f65ed36fc7cf9f206bdb68a0019ee7c6b4709da4e084c4"
dependencies = [
 "crc32fast",
 "miniz_oxide",
 "zlib-rs",
]

[[package]]
name = "libc"
version = "0.2.191"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "65cd87c9a6d60536580b316ad985726104730a5151c99845f2490428ef91240a"

[[package]]
name = "linux-raw-sys"
version = "0.12.1"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "32a66949e030da00e8c7d4434b251670a91556f4144941d37452769c25d58a53"

[[package]]
name = "miniz_oxide"
version = "0.9.1"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "b63fbc4a50860e98e7b2aa7804ded1db5cbc3aff9193adaff57a6931bf7c4b4c"
dependencies = [
 "adler2",
 "simd-adler32",
]

[[package]]
name = "oci-limits-probe"
version = "0.1.0"
dependencies = [
 "flate2",
 "tar",
]

[[package]]
name = "rustix"
version = "1.1.6"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "e5e76742e5294153d4dde1207dbec5bdd81eef6fabdc0d2118babadabfd858aa"
dependencies = [
 "bitflags",
 "errno",
 "libc",
 "linux-raw-sys",
 "windows-sys",
]

[[package]]
name = "simd-adler32"
version = "0.3.10"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "3a219298ac11a56ea9a6d2120044824d6f01aeb034955e7af7bc16858527deea"

[[package]]
name = "tar"
version = "0.4.46"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "3f6221d9a6003c78398e3b239969f352578258df48c8eb051caadae0015bc840"
dependencies = [
 "filetime",
 "libc",
 "xattr",
]

[[package]]
name = "windows-link"
version = "0.2.1"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "f0805222e57f7521d6a62e36fa9163bc891acd422f971defe97d64e70d0a4fe5"

[[package]]
name = "windows-sys"
version = "0.61.2"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "ae137229bcbd6cdf0f7b80a31df61766145077ddf49416a728b02cb3921ff3fc"
dependencies = [
 "windows-link",
]

[[package]]
name = "xattr"
version = "1.7.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "963d6fab92d5504b971dc8bd90ca743c2575e590bc8071ea5bc571598667ae08"
dependencies = [
 "libc",
 "rustix",
]

[[package]]
name = "zlib-rs"
version = "0.6.9"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "aa76918995d776d9dd34d371030be228d021137449771493d56e29f77e4148ac"
PROBE_LOCK
cat > "$D/src/main.rs" <<'PROBE_SOURCE'
use std::{cell::Cell, fs::File, io::{self, Read}, rc::Rc};
use flate2::read::MultiGzDecoder;

struct Meter<R> { inner: R, count: Rc<Cell<u64>>, limit: u64, label: &'static str }
impl<R: Read> Read for Meter<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() { return Ok(0); }
        let remain = self.limit - self.count.get();
        let ask = (remain.saturating_add(1)).min(buf.len() as u64) as usize;
        let n = self.inner.read(&mut buf[..ask])?;
        if n as u64 > remain { return Err(io::Error::other(self.label)); }
        self.count.set(self.count.get() + n as u64);
        Ok(n)
    }
}
fn run(path: &str, compressed: u64, expanded: u64, entries: u64, file: u64) -> Result<(u64,u64,u64), String> {
    let c = Rc::new(Cell::new(0)); let d = Rc::new(Cell::new(0));
    let input = Meter {inner: File::open(path).map_err(|e|e.to_string())?, count:c.clone(),limit:compressed,label:"compressed"};
    let decoded = MultiGzDecoder::new(input);
    let output = Meter {inner:decoded,count:d.clone(),limit:expanded,label:"expanded"};
    let mut archive=tar::Archive::new(output); let mut n=0u64;
    for item in archive.entries().map_err(|e|e.to_string())? {
        let mut item=item.map_err(|e|e.to_string())?;
        if item.header().entry_type().is_file() {
            n+=1; if n>entries {return Err("entries".into())} if item.size()>file {return Err("file".into())}
        }
        io::copy(&mut item, &mut io::sink()).map_err(|e|e.to_string())?;
    }
    let mut output=archive.into_inner();
    io::copy(&mut output, &mut io::sink()).map_err(|e|e.to_string())?;
    Ok((c.get(),d.get(),n))
}
fn main() {
    let a:Vec<String>=std::env::args().collect(); let path=&a[1];
    let c:u64=a[2].parse().unwrap(); let d:u64=a[3].parse().unwrap();
    for (name, cl, dl, el, fl, expected) in [
        ("compressed below", c-1,d,2,5,"compressed"), ("compressed exact",c,d,2,5,"ok"), ("compressed above",c+1,d,2,5,"ok"),
        ("expanded below",c,d-1,2,5,"expanded"), ("expanded exact",c,d,2,5,"ok"), ("expanded above",c,d+1,2,5,"ok"),
        ("count below",c,d,1,5,"entries"), ("count exact",c,d,2,5,"ok"), ("count above",c,d,3,5,"ok"),
        ("file below",c,d,2,4,"file"), ("file exact",c,d,2,5,"ok"), ("file above",c,d,2,6,"ok"),
    ] {
        let r=run(path,cl,dl,el,fl); let status=match &r { Ok(_) => "ok".to_owned(), Err(e)=>e.clone() };
        println!("{name}: {status}; result={r:?}"); assert_eq!(status,expected);
    }
}
PROBE_SOURCE
printf abc > "$D/input/a"
printf 12345 > "$D/input/b"
tar --format=ustar --sort=name --mtime='@0' --owner=0 --group=0 --numeric-owner -C "$D/input" -cf "$D/layer.tar" a b
gzip -n -c "$D/layer.tar" > "$D/layer.tar.gz"
C=$(stat -c %s "$D/layer.tar.gz")
E=$(stat -c %s "$D/layer.tar")
sha256sum "$D/src/main.rs" "$D/Cargo.lock" "$D/layer.tar" "$D/layer.tar.gz"
(cd "$D" && CARGO_HOME="$HOME/.cargo" RUSTUP_HOME="$HOME/.rustup" CARGO_TARGET_DIR="$D/target" timeout -k 3s 90s cargo +1.99.1 run --offline --locked -- "$D/layer.tar.gz" "$C" "$E")
# Remove only this owned $D after use.
```

Observed GNU tar 1.35/gzip 1.15: compressed **120 bytes**, SHA-256 `2973673ad19cb2f23be37e9553f2ded42b9de4e98bad5df1429c1048fe3a625a`; tar stream **10240 bytes**, SHA-256 `15f9ab6f2c3de1adaab2d9f6e0c8bb49a7416b22eb6c5b3d36dec8af0939d10b`. Rust 1.99.1 completed, exit 0; each result was asserted:

| Metric | Limit one below actual | Exact limit | One above actual |
| --- | --- | --- | --- |
| compressed stream, 120 | 119 → `Err(\"compressed\")` | 120 → `Ok((120,10240,2))` | 121 → same success |
| expanded tar stream, 10240 | 10239 → `Err(\"expanded\")` | 10240 → same success | 10241 → same success |
| regular file entries, 2 | 1 → `Err(\"entries\")` | 2 → same success | 3 → same success |
| largest regular file, 5 bytes | 4 → `Err(\"file\")` | 5 → same success | 6 → same success |

Counts are for this fixture and chosen semantics only: `entries` counts regular files, not raw tar extension headers, whiteouts, links or directories; size check is declared logical entry size rather than a full sparse/metadata policy. The one-byte EOF probe intentionally may read one byte beyond the configured input cap to detect excess; in the expanded reader that byte is decoded but not returned to the archive. Decoder buffering can consume compressed bytes ahead. Failures before stream completion do not assert digest validation or cleanup. No filesystem materialization, layer application, digest/diffID verification, concurrent mutation, multi-format compatibility, security behavior or error atomicity was tested. The probe does not alter the previous assessment that production-grade counters and a safe OCI filesystem sink are still required.
