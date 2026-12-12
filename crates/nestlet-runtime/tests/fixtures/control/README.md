# Versioned control guest fixture

This fixture boots a small `/init` which mounts devtmpfs and sysfs, starts the actual `nestlet-agent` as a child, reaps adopted orphan processes, and reports and reaps the agent on exit. On mount, launch or agent failure PID 1 logs the failure and stays alive until the owning host stops the VM. The agent sends the existing readiness bytes and negotiates protocol version 1. Readiness is not application readiness or an isolation guarantee. The separate readiness-only fixture remains unchanged.

When `eth0` exists, init configures `10.0.2.15/24`, default gateway `10.0.2.2` and resolver `10.0.2.3`, matching QEMU's default user-network subnet and DNS forwarder. This requires an attached virtio-net PCI NIC and the built-in IPv4 and virtio-net drivers. The recorded Linux 6.12.63 kernel config has `CONFIG_NET=y`, `CONFIG_INET=y`, `CONFIG_NETDEVICES=y`, `CONFIG_PCI=y` and `CONFIG_VIRTIO_NET=y`; QEMU 11.1.4 reports both the `user` backend and `virtio-net-pci`. With no NIC init continues unchanged, indistinguishable from an intentionally disconnected guest. On detected network setup failure the fixture emits `NESTLET_NETWORK_SETUP_FAILED!` on its serial port; during startup the runtime discards other serial data and detects this fixed marker. This is a cooperative failure signal, not network readiness, and other guests may not emit it. QEMU's DNS forwarder uses the host's configured resolver; a controlled DNS endpoint needs a separate route.
 
The fixture also contains the statically linked `/process` test executable. Its modes `output`, `context`, `hold`, `hold-identified`, `hold-child`, `check-child`, `check-live`, `flood`, `retained-pipe`, and `signal` exercise actual guest processes, binary output, explicit context, streaming, backpressure, retained pipes, process groups and signal exit. The current forwarding smoke instead uses `/network-client server`. These are fixture inputs, not production workloads.

## Reproducible build inputs

The following recipe builds the agent, generated protobuf bindings and fixture offline in an isolated Linux x86-64 build environment. Docker is used only to run the builder, not by Nestlet or the guest. The image digest fixes the native compiler, linker, static libc, shell, archive tools and their libraries; it is not just a version label. The official Rust distribution, protoc archive and Ubuntu cpio package are independently fixed by SHA-256 below. These hashes identify inputs, not an independent security audit. Availability of the image and downloads is not guaranteed. The source tree (including `Cargo.lock`, schema and `init.c`) and readiness fixture are also inputs: a source change can legitimately change the output, and the script's agent hash then needs deliberate review and updating.

On an x86-64 Linux host with Docker, curl and sha256sum, first build the [readiness fixture](../guest/README.md). It must contain kernel SHA-256 `08450c2a4dfd0fb752ad917b56d0c49b9a7f5b3ee92a614e5d3b824009cc4cba` and base disk SHA-256 `a868962514df6e6678042c72d4eebca7b842a2e4edd1df7e00bdf626a6fac15c`. Provision once with network access from the repository root, without mounting any host credentials:

```sh
ROOT=$(pwd -P)
BASE=/absolute/path/to/readiness-fixture
WORK=$(mktemp -d)
IMAGE=catthehacker/ubuntu@sha256:a17ca1ab0676e450e5383024da90a53521edbbcf1e85b13a4d4a20bd5663eaa9
mkdir -p "$WORK"/{inputs,rust-source,rust,protoc,cpio,cargo,a,b}
docker pull "$IMAGE"
curl -fsSL https://static.rust-lang.org/dist/rust-1.99.1-x86_64-unknown-linux-gnu.tar.xz -o "$WORK/inputs/rust.tar.xz"
curl -fsSL https://github.com/protocolbuffers/protobuf/releases/download/v36.2/protoc-36.2-linux-x86_64.zip -o "$WORK/inputs/protoc.zip"
curl -fsSL 'https://archive.ubuntu.com/ubuntu/pool/main/c/cpio/cpio_2.15+dfsg-2.1ubuntu0.1_amd64.deb' -o "$WORK/inputs/cpio.deb"
(cd "$WORK/inputs" && sha256sum -c <<'SUMS'
231fcae47ee950621374725b5fc3b5441d2fbda2955ac45dd7dc816d8876cfe7  rust.tar.xz
121f6c7afe1d4d0e3ea6aab9432038599250134cbf4474cb1167d2c7decd4278  protoc.zip
0bff056aaae6a5180511ddeb80f4829e84b58fc12944f1d5cfb1302884ef449f  cpio.deb
SUMS
)
docker run --rm --pull=never --network=none --cap-drop=ALL --security-opt=no-new-privileges \
  --user "$(id -u):$(id -g)" -v "$WORK:/work" --entrypoint bash "$IMAGE" -ec '
  tar -xf /work/inputs/rust.tar.xz -C /work/rust-source
  /work/rust-source/rust-1.99.1-x86_64-unknown-linux-gnu/install.sh --prefix=/work/rust --without=rust-docs --disable-ldconfig
  unzip -q /work/inputs/protoc.zip -d /work/protoc
  dpkg-deb -x /work/inputs/cpio.deb /work/cpio'
# Fetch only Cargo.lock dependencies into this isolated Cargo home; no host Cargo configuration is mounted.
docker run --rm --pull=never --cap-drop=ALL --security-opt=no-new-privileges \
  --user "$(id -u):$(id -g)" -v "$ROOT:/src:ro" -v "$WORK/rust:/rust:ro" \
  -v "$WORK/cargo:/cargo" -w /src --entrypoint env "$IMAGE" -i HOME=/cargo \
  PATH=/rust/bin:/usr/bin:/bin CARGO_HOME=/cargo /rust/bin/cargo fetch --locked
```

Cargo verifies registry package checksums against `Cargo.lock`; the fetch step requires public registry access. The builder image is third-party, and the pinned protoc and cpio hashes were recorded from HTTPS downloads, not checked against independently authenticated publisher signatures. These pins preserve the selected bytes but do not establish their authenticity. No build or test should download dependencies or guest assets. The two builds below use separate host directories but the same internal `/src` and `/out` paths, preventing absolute build paths from changing the binary. Their containers have no network and are removed after they exit; no daemon configuration or unrelated resources are changed.

```sh
for n in a b; do
  docker run --rm --pull=never --network=none --cap-drop=ALL --security-opt=no-new-privileges \
    --user "$(id -u):$(id -g)" -v "$ROOT:/src:ro" -v "$WORK/rust:/rust:ro" \
    -v "$WORK/protoc:/protoc:ro" -v "$WORK/cargo:/cargo" -v "$WORK/$n:/out" \
    -w /src --entrypoint env "$IMAGE" -i HOME=/out PATH=/rust/bin:/usr/bin:/bin \
    CARGO_HOME=/cargo CARGO_TARGET_DIR=/out/target PROTOC=/protoc/bin/protoc \
    RUSTFLAGS='-C target-feature=+crt-static' /rust/bin/cargo build --locked --offline \
    --release --target x86_64-unknown-linux-gnu -p nestlet-agent
  docker run --rm --pull=never --network=none --cap-drop=ALL --security-opt=no-new-privileges \
    --user "$(id -u):$(id -g)" -v "$ROOT:/src:ro" -v "$BASE:/base:ro" \
    -v "$WORK/cpio:/cpio:ro" -v "$WORK/$n:/out" -w /src --entrypoint env "$IMAGE" \
    -i HOME=/out PATH=/cpio/usr/bin:/usr/bin:/bin bash \
    /src/crates/nestlet-runtime/tests/fixtures/control/build.sh /base \
    /out/target/x86_64-unknown-linux-gnu/release/nestlet-agent /out/fixture
done
cmp "$WORK/a/target/x86_64-unknown-linux-gnu/release/nestlet-agent" "$WORK/b/target/x86_64-unknown-linux-gnu/release/nestlet-agent"
cmp "$WORK"/a/target/x86_64-unknown-linux-gnu/release/build/nestlet-protocol-*/out/nestlet.control.v3.rs \
    "$WORK"/b/target/x86_64-unknown-linux-gnu/release/build/nestlet-protocol-*/out/nestlet.control.v3.rs
for file in bzImage base.qcow2 initramfs.cpio.gz SHA256SUMS; do cmp "$WORK/a/fixture/$file" "$WORK/b/fixture/$file"; done
```

The fixture script verifies the pinned agent, kernel and disk hashes, refuses an existing output directory, compiles `init.c` and `process.c`, and writes `SHA256SUMS`. These output hashes identify artifacts; they are not signatures.

| Artifact | SHA-256 |
| --- | --- |
| `nestlet-agent` | `103c511d1971c0db34758e83b70f6d56634c76e6ffd57dcf8bcba6f9f6d8609e` |
| `nestlet.control.v3.rs` | `f603b0e47cf245a3bc222f2b4c42dcf509d415d6bc6898f83790db609cfe427d` |
| `root/process` | `f26238b3bf145110896e59195cc16f2601650decab0e1038eb16c69049462ad2` |
| `initramfs.cpio.gz` | `1663975d9fe42fd57da7941477780103d96f19bd67ffde08c3d25ec36d75bd37` |

The `workspace-linux` probe checks loopback, the four device nodes and restricted procfs inside the workspace. The `mountpoint-prepare` and `mountpoint-check` commands run outside it to exercise invalid image entries.

This fixture speaks guest control v3. To verify incompatibility, set
`NESTLET_CONTROL_SMOKE_FIXTURE` to the verified pre-v3 fixture (initramfs
SHA-256 `13c0fb1a5268137fd3417e7c2416947c6bac12703a88332646e805378d40b238`),
not the new fixture, and run:

```sh
rustup run 1.99.1 cargo test -p nestlet-runtime --test conformance \
  legacy_guest_control_rejected --locked --offline -- --ignored --exact --nocapture
```

The guest must report transport readiness, then fail v3 negotiation without
starting a workload, and the runtime must remove the stopped instance.

### Historical builds (not current hashes)

The previous fixture used agent SHA-256 `aa708bc1f4b1c09ac2fe709f96527db4b0318a1e6c94f84027a658d4e35b1713` and host GNU cpio 2.15 SHA-256 `ebee6933f4573e88848186138ea0d2ffe563bdbdb3f7991d871724185b817f05`. Its initramfs SHA-256 was `7c4234cf45d17f39120301bb2aa642ab1a5505b3ade6d6fdf97193970d4f7252`.

Historically, two builds of the prior network-capable fixture using the alternative cpio produced identical files, with initramfs SHA-256 `3637bc5d4c640ded643d44c1229a2b7ab75aeda9208d37366331b2269c515aae` and `/init` SHA-256 `2a968eb71b1211af100a382d8cd8010951436eb4a4d447781eb67a48e28da329`. An earlier fixture with initramfs SHA-256 `a2d237bb9eb22444ca8bfca54b3d5d3c93d6b70c74a1de58b1045da79fa693a7` passed the two disconnected guest tests.

To compare two builds of the current source with the matching cpio binary and already-built pinned agent, set `ROOT`, `BASE` and `IMAGE` as above and `AGENT` to the agent binary, then:

```sh
printf '%s  %s\n' ebee6933f4573e88848186138ea0d2ffe563bdbdb3f7991d871724185b817f05 /usr/bin/cpio | sha256sum -c -
OUT=$(mktemp -d)
mkdir "$OUT/a" "$OUT/b"
for n in a b; do
  docker run --rm --pull=never --network=none --cap-drop=ALL --security-opt=no-new-privileges \
    --user "$(id -u):$(id -g)" -v "$ROOT:/src:ro" -v "$BASE:/base:ro" \
    -v "$AGENT:/agent:ro" -v /usr/bin/cpio:/usr/local/bin/cpio:ro \
    -v "$OUT/$n:/out" -w /src --entrypoint bash "$IMAGE" \
    /src/crates/nestlet-runtime/tests/fixtures/control/build.sh /base /agent /out/fixture
done
for file in bzImage base.qcow2 initramfs.cpio.gz SHA256SUMS; do
  cmp "$OUT/a/fixture/$file" "$OUT/b/fixture/$file"
done
sha256sum "$OUT/a/fixture"/{bzImage,base.qcow2,initramfs.cpio.gz} "$OUT/a/fixture/root"/{init,process,agent}
```

The two disconnected smoke commands are:

```sh
for test in guest_control guest_process_execution; do
  NESTLET_CONTROL_SMOKE_FIXTURE="$OUT/a/fixture" rustup run 1.99.1 cargo test \
    -p nestlet-runtime --test conformance "$test" --locked --offline -- --ignored --exact --nocapture
done
```

## Local real-guest network tests

These ignored tests use a static Go test helper as both a guest client and
host-local DNS, HTTP, HTTPS and recording HTTP/CONNECT proxy servers. The guest
client resolves `fixture.invalid` using a Go resolver explicitly directed to
the test-owned DNS server through `10.0.2.2`; this is real guest resolution
over the controlled route; that test alone does not test the guest's default
resolver or QEMU's DNS forwarder. The host fixtures bind loopback with
OS-selected ports; the API forwarding test requires host ports 38191 and 38192
to be free and owns a separate collision listener. No host DNS or firewall
settings change.

On Linux 7.3.8-1-cachyos x86-64, QEMU and qemu-img 11.1.4, Rust 1.99.1
and the inputs below, both tests and the isolated default-DNS test passed. The HTTPS client verifies its test CA
and hostname; the negative hostname test is expected to produce a server-side
TLS `bad certificate` message. It must not be interpreted as a failed test
unless the test itself fails. The proxy test uses `ProcessRequest::use_proxy`
and checks both HTTP and CONNECT at the recording proxy. This demonstrates
only this Go client's cooperative behavior, not arbitrary clients, mandatory
proxying, Docker, isolation, or other platforms.

From the repository root, start with an already built control fixture from the
recipe above. The recorded base control fixture had initramfs SHA-256
`7c4234cf45d17f39120301bb2aa642ab1a5505b3ade6d6fdf97193970d4f7252`.
The following alternative requires Linux x86-64, Docker with the Go image
already available locally (`golang:1.26-bookworm`, image ID
`sha256:dc40a13b61304647ed7e5d581d246b86413dfc29d63c6d018310feb93cd98fc0`),
Bash, GNU cpio, gzip and sha256sum. The image is used only to build the
fixture helper, not by Nestlet or the guest. The
network-disabled build has no external Go modules and does not download
dependencies. No reproducibility claim is made for independent Go builds.

```sh
ROOT=$(pwd -P)
BASE=/absolute/path/to/control-fixture
OUT=$(mktemp -d)
IMAGE=sha256:dc40a13b61304647ed7e5d581d246b86413dfc29d63c6d018310feb93cd98fc0

docker run --rm --pull=never --network=none --user "$(id -u):$(id -g)" \
  -v "$ROOT:/src:ro" -v "$OUT:/out" -w /src --entrypoint env "$IMAGE" \
  HOME=/out GOENV=off GOTOOLCHAIN=local GO111MODULE=off GOPROXY=off \
  GOCACHE=/out/cache CGO_ENABLED=0 \
  go build -trimpath -buildvcs=false -o /out/network-helper \
  /src/crates/nestlet-runtime/tests/fixtures/control/network.go

for n in a b; do
  bash crates/nestlet-runtime/tests/fixtures/control/build-network.sh \
    "$BASE" "$OUT/network-helper" "$OUT/$n"
done
for file in bzImage base.qcow2 initramfs.cpio.gz SHA256SUMS; do
  cmp "$OUT/a/$file" "$OUT/b/$file"
done
sha256sum "$OUT/network-helper" "$OUT/a"/{bzImage,base.qcow2,initramfs.cpio.gz}
```

The recorded helper SHA-256 was
`01de06533605fd2adafe63b5331496b73afe1b8da529ac478dd94ddb86dd3cd3`,
kernel SHA-256
`08450c2a4dfd0fb752ad917b56d0c49b9a7f5b3ee92a614e5d3b824009cc4cba`,
disk SHA-256
`a868962514df6e6678042c72d4eebca7b842a2e4edd1df7e00bdf626a6fac15c`,
and augmented initramfs SHA-256
`2dcc26e4cb02c7a711380f620438dae04f067d089755d14f9be58be678278932`.
Two packages assembled from the same helper produced identical bytes; this
does not demonstrate that the Go helper itself builds reproducibly. The
assembler verifies the base fixture's `SHA256SUMS` and extracts its required
members from the verified initramfs, rather than trusting its `root` directory.
These checksums identify bytes, not independent signatures.

Run with Rust 1.99.1 and the locked Cargo dependencies available offline,
`protoc` 36.2 (or `PROTOC` pointing to it), `qemu-system-x86_64`, `qemu-img`,
`sha256sum`, accessible `/dev/kvm`, and a host CPU compatible with the guest:

```sh
for test in local_dns_http_https_and_proxy forwarding_collision_and_isolation; do
  NESTLET_CONTROL_SMOKE_FIXTURE="$OUT/a" \
  NESTLET_NETWORK_HELPER="$OUT/network-helper" \
    rustup run 1.99.1 cargo test -p nestlet-runtime --test conformance \
    "$test" --locked --offline -- --ignored --exact --nocapture
done
```

To test the guest's default resolver and QEMU DNS forwarding against a
controlled local DNS server, additionally run:

```sh
NESTLET_CONTROL_SMOKE_FIXTURE="$OUT/a" \
NESTLET_NETWORK_HELPER="$OUT/network-helper" \
  bash crates/nestlet-runtime/tests/fixtures/control/test-default-dns.sh
```

This runner requires `unshare`, `mount`, `ip`, user namespaces and permission
to create private network and mount namespaces, in addition to the preceding
prerequisites. It creates private user, network and mount namespaces, enables
their loopback, bind-mounts a private resolver configuration and owns the DNS
server on that namespace's `127.0.0.1:53`. It does not modify host DNS or
firewall settings. The guest uses its default resolver and the test checks the
DNS request reached the owned server via QEMU's forwarder. This demonstrates
only the isolated configuration, not general DNS behavior or a security boundary.

The tests explicitly fail on missing fixture variables, files, tools,
checksums or KVM. They own their local services and child processes and use
bounded network and process waits. The forwarding listener alone is not
evidence that the guest API is ready.

On the same host, 12 lifecycle tests passed. The C failure-signal harness was
compiled and run as follows, printing `NESTLET_NETWORK_SETUP_FAILED!`:

```sh
HARNESS_DIR=$(mktemp -d)
cc -Wall -Wextra -Werror \
  crates/nestlet-runtime/tests/fixtures/control/network-failure-test.c -o "$HARNESS_DIR/network-failure-test"
timeout 3s "$HARNESS_DIR/network-failure-test"
rm -rf -- "$HARNESS_DIR"
```

This harness is not a real-VM test. `bash scripts/test-verify.sh` and
`bash scripts/verify.sh local` also passed.

## Local connectivity probe

The following optional probe uses GCC, static libc, cpio, gzip, QEMU and KVM. It boots a separate temporary init that uses the fixture's actual network setup, and owns two bounded servers on `127.0.0.1`: UDP 38445 and TCP 38446. If either port is in use, it fails rather than touching another service. TCP uses `SO_REUSEADDR` only to allow reruns after closed connections enter TIME_WAIT; UDP does not share its port. It sends a DNS query directly to `10.0.2.2:38445` and an HTTP request to `10.0.2.2:38446`; it does not test the guest's system resolver or QEMU's DNS forwarder. No host DNS or firewall settings are changed.

```sh
F="$ROOT/crates/nestlet-runtime/tests/fixtures/control"
PROBE=$(mktemp -d)
mkdir -p "$PROBE/root"/{dev,sys,etc}
gcc -D_GNU_SOURCE -static -Os -Wall -Wextra -Werror -Wl,--build-id=none "$F/network-probe.c" -o "$PROBE/root/init"
(cd "$PROBE/root" && printf '.\n./dev\n./sys\n./etc\n./init\n' | cpio --quiet -o -H newc | gzip -n > "$PROBE/probe.cpio.gz")
gcc -Wall -Wextra -Werror "$F/network-probe-host.c" -o "$PROBE/probe-host"
"$PROBE/probe-host" "$BASE/bzImage" "$PROBE/probe.cpio.gz"
rm -rf -- "$PROBE"
```

On the host above this probe returned `HOST_DNS_OK`, `HOST_HTTP_OK`, `DNS_PROBE_OK` and `HTTP_PROBE_OK`. It demonstrates only those local endpoint routes, not public DNS, HTTPS, proxying, application readiness or isolation.
