# Offline OCI tool evaluation

## Scope and findings

On Linux x86_64, skopeo 1.25.2 copied a local OCI layout and umoci 0.6.0 unpacked the same two-layer fixture, applying its whiteout and opaque-directory marker. Copying is not extraction. Both rejected a missing blob and an equal-size, valid gzip whose digest differed. A later rootless runc experiment executed an explicit Rust binary after two earlier attempts failed due to the bundle configuration. Rust's generic `tar` unpack did **not** apply OCI whiteouts.

These observations do not establish safe handling of untrusted images, bounded processing, atomic cache publication, or an approved security boundary. They do not select a materializer. The fixture has no runnable workload in its image: `/sentinel` is intentionally nonexistent metadata. It is not the complete runnable fixture required by task 2.1, and no Nestlet guest was tested here.

Image operations used local inputs. The principal comparisons ran in a bubblewrap network namespace with the host filesystem read-only and the owned scratch directory writable; the separately shown platform inspection and fresh bundle preparation were not network-isolated. No Docker socket, daemon, sudo, host-global installation, or remote image was used. Tool packages alone were downloaded over the network. The original scratch was `/tmp/oci-eval.9yzMdV`; use a new private scratch directory for reproduction. Test inputs were benign, not security payloads. Runtime behavior and privileges are specific to this host and configuration.

## Versions, provenance, prerequisites

| Tool | Observed version and license | Provenance and SHA-256 |
| --- | --- | --- |
| skopeo | 1.25.2, commit `bd981d14098835b559d02e7ca46d2a9696490e12`, package license Apache-2.0 | Arch package `skopeo-1.25.2-1-x86_64.pkg.tar.zst`: `b1aa16287ef5352a4cf4beac52ce4ede0d43b9b9f68c0871fcd0b20a84179d5f`; binary: `be653ab5dcb05ab067ec10db44914102bc24c66f6fa07614f94b5d1d3d442461` |
| umoci | `0.6.0~git1c44d6f2f9e4b50f5d2a99463f540acf9915dd47`, package license Apache-2.0 | Arch package `umoci-0.6.0-1-x86_64.pkg.tar.zst`: `42c04fe580017b8758140c18cbd4493085ec730a712b13214a75429563cb9401`; binary: `ecd9b36501c5141000908d99a9c0830ff0a71a16ac24190fbcac287babf7d177` |
| runc | 1.6.0, `1.6.0-1-0-gdeb7402-dirty`, runtime spec 1.3.0, libseccomp 2.6.2, libpathrs 0.2.7; local package license Apache-2.0 | Preinstalled host binary |
| Rust crates | `oci-client` 0.18.0, `oci-spec` 0.10.0: Apache-2.0; `tar` 0.4.46, `flate2` 1.1.11: MIT OR Apache-2.0 | Existing local Cargo cache; flate2 was not exercised directly |

Additional observed prerequisites: bubblewrap 0.13.1; user namespaces enabled (`unshare -Ur true` exited 0); GNU tar 1.35; jq 1.8.2; gzip 1.15; Rust 1.100.1/Cargo 1.100.1 and the repository-pinned Rust 1.99.1 (`58cf8f9c3 2026-10-13`). The local binaries can require host shared libraries. A static musl Rust target was installed for the runc experiment. Transitive licenses and advisories were not audited; advisory status is unknown.

The packages were downloaded from the Arch mirror and extracted locally, **without signature or supply-chain verification**. The hashes below record what was observed, not independent authentication. Mirror files may change or disappear:

```sh
D=$(mktemp -d)
for p in skopeo-1.25.2-1-x86_64.pkg.tar.zst umoci-0.6.0-1-x86_64.pkg.tar.zst; do
  curl -fsSL "https://geo.mirror.pkgbuild.com/extra/os/x86_64/$p" -o "$D/$p"
  bsdtar -xf "$D/$p" -C "$D" usr/bin
done
sha256sum "$D"/*.zst "$D"/usr/bin/*
"$D/usr/bin/skopeo" --version
"$D/usr/bin/umoci" --version
```

## Fixture recipe

Save the following **original** script as `$D/fixture.sh` and execute `bash "$D/fixture.sh"` in an empty scratch directory. It creates all source files from literals, sets tar ownership and timestamps and uses gzip without timestamps; it requires no image downloads. Its recorded SHA-256 was `6ffa973d350c626e31be321042e652592189be68158187569424e211bc920c6b`. The original scratch later reused the loose `config.json` for runc; the config blob under `image/blobs/sha256/` remains the authoritative fixture input.

```bash
#!/usr/bin/env bash
set -euo pipefail
D=$(cd "$(dirname "$0")" && pwd)
cd "$D"
mkdir -p lower/dir upper/dir image/blobs/sha256
printf 'keep\n' > lower/keep
printf 'remove\n' > lower/remove
printf 'old\n' > lower/dir/old
printf '' > upper/.wh.remove
printf '' > upper/dir/.wh..wh..opq
printf 'new\n' > upper/dir/new
ln -sf keep lower/link
for x in lower upper; do tar --sort=name --mtime='@0' --owner=0 --group=0 --numeric-owner -C "$x" -cf "$x.tar" .; gzip -n -c "$x.tar" > "$x.tar.gz"; done
blob() { local f=$1 h; h=$(sha256sum "$f" | cut -d' ' -f1); cp "$f" "image/blobs/sha256/$h"; printf '%s' "$h"; }
L=$(blob lower.tar.gz); U=$(blob upper.tar.gz); LD=$(sha256sum lower.tar | cut -d' ' -f1); UD=$(sha256sum upper.tar | cut -d' ' -f1)
jq -cn --arg l "$LD" --arg u "$UD" '{architecture:"amd64",os:"linux",config:{Env:["FIXTURE=yes"],WorkingDir:"/",User:"1000:1000",Entrypoint:["/sentinel"]},rootfs:{type:"layers",diff_ids:[("sha256:"+$l),("sha256:"+$u)]}}' > config.json
C=$(blob config.json)
jq -cn --arg c "$C" --arg l "$L" --arg u "$U" --argjson cs "$(stat -c %s config.json)" --argjson ls "$(stat -c %s lower.tar.gz)" --argjson us "$(stat -c %s upper.tar.gz)" '{schemaVersion:2,mediaType:"application/vnd.oci.image.manifest.v1+json",config:{mediaType:"application/vnd.oci.image.config.v1+json",digest:("sha256:"+$c),size:$cs},layers:[{mediaType:"application/vnd.oci.image.layer.v1.tar+gzip",digest:("sha256:"+$l),size:$ls},{mediaType:"application/vnd.oci.image.layer.v1.tar+gzip",digest:("sha256:"+$u),size:$us}]}' > manifest.json
M=$(blob manifest.json)
jq -cn --arg m "$M" --argjson s "$(stat -c %s manifest.json)" '{schemaVersion:2,manifests:[{mediaType:"application/vnd.oci.image.manifest.v1+json",digest:("sha256:"+$m),size:$s,platform:{os:"linux",architecture:"amd64"},annotations:{"org.opencontainers.image.ref.name":"fixture"}}]}' > image/index.json
printf '{"imageLayoutVersion":"1.0.0"}\n' > image/oci-layout
printf 'manifest=%s lower=%s upper=%s config=%s\n' "$M" "$L" "$U" "$C"
sha256sum lower.tar upper.tar image/index.json
```

Observed SHA-256 with the versions above:

```text
lower.tar         b039c02219416babfbf6642f5ffcebdc9bb87cb88b0697f8b5a9cbc0074d1ea2
upper.tar         ad78c258f964128823721c759b6fd4b6a1e6269304eb3548acb2a0ac35554c93
lower.tar.gz      8e88970b9168f783a1204c3e234ec116389f7295d97120664cacce7f90e11348
upper.tar.gz      99a9a113b2b66890de6c22c04a35ff9c5270374ffef164913856b236a20fc936
config blob       623f1dad8a1f76a47cef6dc235a57cc52937ded9f890a879295bb9eef041959c
manifest blob     d42fa4a49a49ea6f6788c2e874982d2d920cae112b1e3d4c839451edd2a0eb66
image/index.json  13d3c9a82a09096bc8e97852b2ab2b5195becb85ca1eaeb88237f8c2b8a7cfc5
image/oci-layout  561356159fc692da9a55978e206a495b7835abcc4778fa9d13138a0530304878
```

Lower contains `keep`, `remove`, `dir/old`, and `link -> keep`; upper contains `.wh.remove`, `dir/.wh..wh..opq`, and `dir/new`. Image config declares Linux/amd64, `FIXTURE=yes`, cwd `/`, user `1000:1000`, and ENTRYPOINT `/sentinel`.

## Local transfer and extraction

With `$D` containing the fixture and extracted tools, run:

```sh
bwrap --unshare-net --ro-bind / / --bind "$D" "$D" --dev /dev --proc /proc /bin/bash -c '
  D="$1"; S="$D/usr/bin/skopeo"; U="$D/usr/bin/umoci"
  "$S" inspect --raw oci:"$D/image":fixture > "$D/inspect.json"
  "$S" copy --insecure-policy oci:"$D/image":fixture oci:"$D/copied":copy
  "$U" unpack --rootless --image "$D/image:fixture" "$D/bundle"
  find "$D/bundle/rootfs" -printf "%P %y %l\n" | sort
  cat "$D/bundle/rootfs/keep" "$D/bundle/rootfs/dir/new"
' _ "$D"
```

All three image commands exited 0. `find` immediately after unpack printed:

```text
 d
dir d
dir/new f
keep f
link l keep
```

`cat` printed `keep` and `new`. Thus this case removed the whiteouted file and old opaque-directory content while preserving the other file and benign relative symlink. The generated runtime config had `process.args: ["/sentinel"]`; unpack did not execute it, and that bundle was not started with that command. `--insecure-policy` was used only for the local comparison and is not a production trust policy.

## Corruption, absence, formats and platform

The following commands create separate owned inputs and run the tool operations without network. Preserve the original `image` and use fresh output names:

```sh
H=$(jq -r '.layers[0].digest|split(":")[1]' "$D/manifest.json")
cp -a "$D/image" "$D/bad-gzip-header"
printf '\001' | dd of="$D/bad-gzip-header/blobs/sha256/$H" bs=1 seek=4 conv=notrunc status=none
sha256sum "$D/bad-gzip-header/blobs/sha256/$H"
stat -c '%s' "$D/bad-gzip-header/blobs/sha256/$H"
gzip -t "$D/bad-gzip-header/blobs/sha256/$H"
cp -a "$D/image" "$D/missing"
rm "$D/missing/blobs/sha256/$H"
cp -a "$D/image" "$D/malformed-index"
printf '{not-json\n' > "$D/malformed-index/index.json"
cp -a "$D/image" "$D/unknown-media"
jq '.layers[0].mediaType="application/x-unknown-layer"' "$D/manifest.json" > "$D/unknown-manifest.json"
M=$(sha256sum "$D/unknown-manifest.json" | cut -d' ' -f1)
cp "$D/unknown-manifest.json" "$D/unknown-media/blobs/sha256/$M"
jq --arg h "$M" --argjson s "$(stat -c %s "$D/unknown-manifest.json")" \
  '.manifests[0].digest=("sha256:"+$h)|.manifests[0].size=$s' \
  "$D/image/index.json" > "$D/unknown-media/index.json"
bwrap --unshare-net --ro-bind / / --bind "$D" "$D" --dev /dev --proc /proc /bin/bash -c '
  D="$1"
  for x in bad-gzip-header missing malformed-index unknown-media; do
    "$D/usr/bin/skopeo" copy --insecure-policy "oci:$D/$x:fixture" "oci:$D/copy-$x:x"
    echo "$x skopeo=$?"
    "$D/usr/bin/umoci" unpack --rootless --image "$D/$x:fixture" "$D/bundle-$x"
    echo "$x umoci=$?"
  done
' _ "$D"
```

- The changed gzip header left the blob 219 bytes and `gzip -t` exited 0. Its new SHA-256 was `f406040023fc30075a83e7c4d47e841c3cce4bbef0c4e29641a32f196f641483`, versus the original descriptor `8e88970b9168f783a1204c3e234ec116389f7295d97120664cacce7f90e11348`. Skopeo exited 1 with `Digest did not match`; umoci exited 1 with `verified reader digest mismatch`. This distinguishes digest checking from length and gzip validity for this input.
- Both exited 1 on the missing blob with `no such file or directory`, naming the blob.
- Both exited 1 on malformed index JSON with `invalid character 'n' looking for beginning of object key string`.
- The unknown-media manifest SHA-256 was `a59fe3472d23e6a76993f0146fafaac298e4a7815ca96c94beb2dbb972bd9499`. Skopeo copy exited 0, while umoci exited 1 with `unsupported mediatype: application/x-unknown-layer`. A successful copy is not evidence that a layer can be unpacked or that all media types have been validated.

An earlier separate test appended `X` to the lower blob. Skopeo exited 1 with a digest mismatch and umoci exited 1 with `verified reader size mismatch`. After failure, `badbundle` and one blob in `badcopy` remained; `badcopy/index.json` was absent. Do not assume complete cleanup or transactional publication by either helper.

A separate platform experiment changed only the index descriptor, leaving the image config amd64:

```sh
cp -a "$D/image" "$D/arm"
jq '.manifests[0].platform.architecture="arm64"' "$D/image/index.json" > "$D/arm/index.json"
bwrap --unshare-net --ro-bind / / --bind "$D" "$D" --dev /dev --proc /proc \
  "$D/usr/bin/umoci" unpack --rootless --image "$D/arm:fixture" "$D/armbundle"
"$D/usr/bin/skopeo" --override-arch arm64 inspect --raw "oci:$D/image:fixture" >/dev/null
```

Both exited 0. In particular, umoci did not enforce the required Linux/amd64 selection or reject this index/config contradiction in that test. Raw inspect alone does not demonstrate platform selection. Ambiguous multi-platform indexes were not tested.

## Rootless daemonless runtime

The first runc bundle attempt explicitly configured `/hello` but removed all mounts. It failed with exit 1: `get safe procfs handle: ... /proc ... No such file or directory`. After creating the rootfs `proc` directory, a second attempt failed with exit 1 while configuring `/dev`: `SecureJoin .../dev/stdin: too many levels of symbolic links`. Neither produced successful process output; these failures do not prove runc cannot work.

A subsequent **fresh** umoci bundle retained the default mounts and provided `proc` and `dev` directories. The owned static Rust program and config were constructed as follows (Rust's `x86_64-unknown-linux-musl` target is a prerequisite):

```sh
printf 'fn main(){println!("runc-explicit-ok uid={} env={}",std::env::var("USER").unwrap_or_default(),std::env::var("FIXTURE").unwrap_or_default());}\n' > "$D/hello.rs"
"$D/usr/bin/umoci" unpack --rootless --image "$D/image:fixture" "$D/runtime-fresh"
rustc --target x86_64-unknown-linux-musl -o "$D/runtime-fresh/rootfs/hello" "$D/hello.rs"
mkdir -p "$D/runtime-fresh/rootfs/proc" "$D/runtime-fresh/rootfs/dev"
cp "$D/runtime-fresh/config.json" "$D/runtime-fresh/config-original.json"
jq '.process.terminal=false | .process.args=["/hello"] |
 .process.user={"uid":0,"gid":0} |
 .process.capabilities={"bounding":[],"effective":[],"inheritable":[],"permitted":[],"ambient":[]} |
 .linux.namespaces |= map(select(.type != "cgroup")) | del(.linux.resources)' \
 "$D/runtime-fresh/config-original.json" > "$D/runtime-fresh/config.json"
bwrap --unshare-net --ro-bind / / --bind "$D" "$D" --dev /dev --proc /proc \
 runc --root "$D/runc-state-fresh" run --bundle "$D/runtime-fresh" oci-eval-fresh
```

The observed binary SHA-256 was `dd1e91ec95df8cac9a1f74d643e9df7e904d8ff1ac5504e4e9eaa0aa31421f9c`. The fresh attempt exited 0 and printed `runc-explicit-ok uid= env=yes`. The configured container uid 0 was mapped to the unprivileged host user; the printed empty `uid=` is the `USER` environment variable, **not an effective UID measurement**. This demonstrates an explicit process in one daemonless local bundle, not OCI layout extraction by runc, Nestlet guest integration, measured identity, lifecycle completeness, or security approval. The config intentionally replaced the original ENTRYPOINT.

## Rust library comparison

An offline probe was compiled with the installed Cargo cache using `oci-client = "=0.18.0"`, `oci-spec = "=0.10.0"`, and `tar = "=0.4.46"`. The recorded lockfile SHA-256 was `c31b49a5c65ad6fd53733c69a46d477bb4f0460b7691fc158f0c19cd0fcfc038`; its source was:

```rust
use std::{fs::File, path::Path};
fn main() {
    let root = std::env::args().nth(1).unwrap();
    let l = oci_spec::image::OciLayout::from_file(Path::new(&root).join("oci-layout")).unwrap();
    println!("layout={l:?}");
    let reference: Result<oci_client::Reference, _> = format!("oci:{root}:fixture").parse();
    println!("oci reference={reference:?}");
    let mut ar = tar::Archive::new(File::open(Path::new(&root).parent().unwrap().join("lower.tar")).unwrap());
    for e in ar.entries().unwrap() { let e = e.unwrap(); println!("entry={} kind={:?}", e.path().unwrap().display(), e.header().entry_type()); }
}
```

`CARGO_TARGET_DIR="$D/target-1.99.1" cargo +1.99.1 run --offline --locked -- "$D/image"` exited 0 using that lockfile and cached dependencies. It printed `layout=OciLayout { image_layout_version: "1.0.0" }`, `oci reference=Err(ReferenceInvalidFormat)`, and the tar entries including the benign symlink. This is parsing the layout marker with **oci-spec**, not layout loading by oci-client. Source inspection of `oci-client 0.18.0` describes an OCI Distribution registry client (`src/lib.rs:1`, `src/client.rs:283-287`); no direct local-layout transport was identified. The reference rejection and inspection do not prove no other component could implement local layout reading.

For layering, the source of `tar 0.4.46` exposes archive and entry unpacking; a search for `whiteout`, `opaque`, and `layer` in `src` found no matches. A separate benign offline Rust 1.99.1 probe unpacked the two original tar files sequentially into a fresh directory, using:

```rust
use std::{fs::File, path::Path};
fn main() -> std::io::Result<()> {
    let root = std::env::args().nth(1).expect("scratch directory");
    let root = Path::new(&root);
    let out = root.join("rust-tar-root");
    std::fs::create_dir(&out)?;
    for layer in ["lower.tar", "upper.tar"] {
        tar::Archive::new(File::open(root.join(layer))?).unpack(&out)?;
    }
    for path in ["keep", "remove", ".wh.remove", "dir/old", "dir/new", "dir/.wh..wh..opq"] {
        println!("{path}={}", out.join(path).exists());
    }
    Ok(())
}
```

The probe source SHA-256 was `9f56d791c30c4f5341e32b9dd81a510716d80160de48210b596766bd0615b9fa`. It exited 0 and printed all six values `true`: `keep`, `remove`, `.wh.remove`, `dir/old`, `dir/new`, and `dir/.wh..wh..opq`. Generic tar unpack therefore did not implement OCI whiteout or opaque-directory semantics in this case. It does not establish link safety or extraction containment. Neither probe covers all compatibility of the project or transitive dependencies.

## Limits and untested behavior

The examined `umoci --help`, `umoci unpack --help`, `umoci raw unpack --help`, `skopeo --help`, `skopeo copy --help`, and packaged `umoci-unpack`, `umoci-raw-unpack`, and `skopeo-copy` manuals did not identify explicit controls for compressed bytes, decompressed bytes, individual-file size, or number of entries. This is limited to the inspected interfaces and documentation, not proof no internal mechanism or other API exists. Skopeo `--image-parallel-copies` limits concurrent layer copies, not content size or entry count; compression flags select transformations. No resource-limit enforcement was tested and no process ulimit is asserted equivalent.

Traversal, absolute paths and links, hardlinks, link chains, special files, decompression bombs, resource exhaustion, invalid diffIDs, concurrent no-replace publication, durability and guest attachment were not tested. Only a harmless relative symlink was exercised. The experiments do not establish safe handling of malicious archives, a security boundary, registry/authentication behavior, production isolation, or a cache design. Review of supply chain, adversarial behavior, limits and trust/privilege boundaries remains necessary before implementation.
