# Offline OCI workspace fixture

This fixture builds a local OCI image layout, not a boot disk. It contains two
uncompressed Linux/amd64 layers: the lower has `/preserved.txt`, `/removed.txt`
and the statically linked `/workload`; the upper has the OCI whiteout
`/.wh.removed.txt`. Correct layer application keeps the first file and removes
the second. `/workload explicit argument` prints `oci fixture workload explicit
argument`. The image's ENTRYPOINT is `/workload` and CMD is `sentinel`: if run
together with permission to write `/`, they create `/oci-entrypoint-ran` with
`ENTRYPOINT CMD ran` inside the image filesystem. If writing fails the process
exits nonzero. This is an observable sentinel, not an instruction to run it;
preparation and workspace startup must not execute image commands.

The real-guest test also runs `/workload context` to print the working
directory, IDs and the `FIXTURE`/`EXTRA` environment variables, `/workload
serve` to answer one line on guest port 8080, `/workload fetch PORT` to read a
line from the host gateway `10.0.2.2`, and `/workload check-no-entrypoint` to
prove the image ENTRYPOINT/CMD sentinel was never created.

The cache integration test calls `/workload write-private` inside the first
instance to create `/private-marker`. It calls `/workload check-original` in
a second instance before and after the first stops to verify that the marker
is absent and the preserved lower file still has its original contents.

## Inputs and build

Use Linux x86-64, Bash, GCC and its static libc headers/libraries, GNU binutils,
GNU tar (ustar), jq, and coreutils (`realpath`, `sha256sum`, `wc`, `cp`). The
only workload source is this directory's `workload.c`; no external binary,
image, network, Docker, privileges or source mutation is used. The output is
specific to the installed compiler, static libc, linker and tools, which are
not pinned by this recipe. `build-info.txt` records tool versions and SHA-256
of the source, build script and produced workload. `SHA256SUMS` records every
layout file and blob; OCI descriptors contain their own SHA-256 and byte size.
These are local identity checks, not signatures or proof of authenticity.

From the repository root, with an existing parent directory and a destination
that does **not** exist:

```sh
F=crates/nestlet-runtime/tests/fixtures/oci
bash "$F/build.sh" /data/projects/oci-fixture-output
(cd /data/projects/oci-fixture-output/layout && sha256sum -c ../SHA256SUMS)
```

The fixture path is `/data/projects/oci-fixture-output/layout`; select the
`fixture` reference from its `index.json`. `mkdir` refuses a preexisting
output, including a symlink, rather than overwriting it. A failure may leave a
partial output; inspect ownership before removing it and use a new path for a
retry. Layer archive order, owner, group and timestamps are fixed; that does not
establish reproducibility across compiler, libc or tool versions. Keep
`build-info.txt` and `SHA256SUMS` with the layout. No generated binaries are
versioned.

### Pinned build environment

To pin the compiler, linker, tar and jq, run the check inside the same builder
image the control fixture uses, with no network and a read-only source mount:

```sh
IMAGE=catthehacker/ubuntu@sha256:a17ca1ab0676e450e5383024da90a53521edbbcf1e85b13a4d4a20bd5663eaa9
OUT=$(mktemp -d)
docker run --rm --pull=never --network=none --cap-drop=ALL \
  --security-opt=no-new-privileges --user "$(id -u):$(id -g)" \
  -v "$PWD:/src:ro" -v "$OUT:/out" -w /src --entrypoint env "$IMAGE" \
  -i HOME=/out PATH=/usr/bin:/bin \
  bash /src/crates/nestlet-runtime/tests/fixtures/oci/check.sh /out/check
```

Two builds in the pinned image produced identical `SHA256SUMS` for the
HTTP-capable workload. Its `index.json` SHA-256 is
`b823da91938f896186c2e6e36af1cbe4efa4733f12d25f9b1775eb90c6788de8`.
The workload's explicit `serve-http` mode listens on guest port 8080 and
returns `EXTRA` followed by a newline for the host gRPC smoke. The earlier
index hash `e0648c2b…` identifies the fixture before that mode was added.
Both hashes are older than `forge ADDRESS tcp|udp FIRST LAST`, which hands the
gateway raw packets for any address, `127.0.0.1` included, and prints the TCP
ports that answer.

## Controlled guest and agent

The image must be used with a **separate** controlled guest and agent; it
contains neither. Follow [the control fixture instructions](../control/README.md)
and their [readiness guest inputs](../guest/README.md) to create and verify a
local snapshot, including source, toolchain, agent and output hashes. For a
concrete historical example the real-agent experiment used
`/tmp/nestlet-reviewfix.VwUaZlie/a` (temporary and possibly absent); its
provenance and recorded artifact hashes are in
[real-agent attachment evidence](../../../../../openspec/changes/oci-workspace-images/evidence/real-agent-attachment.md).
Use the current agent and initramfs hashes in the control README, not the
historical experiment's binaries.
Follow the linked recipe with already provisioned local inputs for offline
construction; its initial provisioning commands require network and Docker.
A hash alone cannot regenerate or authenticate a missing snapshot. No VM is
started by this fixture.

## Isolated check

```sh
bash "$F/check.sh" /data/projects/oci-fixture-check
```

This builds into a new exclusive directory, verifies the layout checksum list,
each descriptor digest and size, platform, two layers, diff IDs, whiteout,
lower contents and sentinel metadata. It extracts only the just-built benign
workload and runs its explicit non-sentinel mode on the host. It does not
execute image metadata commands, apply OCI layers, start a VM, or test a
materializer. It leaves the check directory for inspection; remove it only
after confirming ownership. It requires the same build tools and host CPU
compatibility as the build. Neither this check nor these hashes establish an
isolation or security guarantee.
