# `@nestlet/client`

TypeScript client for Nestlet's `nestlet.host.v1.Workspaces` on a local Unix socket. It owns lease renewal and release; callers own application-level readiness. Importing the package or creating a client does not start a host. This package is experimental.

## Build and pack locally

From this directory, with Node 24, npm and the repository's pinned `protoc` 36.2 (or `PROTOC` set):

```sh
npm ci --ignore-scripts
npm run verify
npm pack
```

Install the resulting tarball into the consumer. It contains ESM JavaScript and TypeScript declarations; the gRPC bindings are generated from Nestlet's canonical proto during the build. No `protoc`, guest descriptor or Nestlet source checkout is required in the consumer.

## Open a workspace

For an already running [Nestlet host](../../docs/runtime/README.md#host-grpc-wire-contract):

```ts
import { createNestletClient } from '@nestlet/client';

const client = createNestletClient({ socketPath: '/private/nestlet/host.sock' });
try {
  const lease = await client.acquire({
    imageId: 'http',
    argv: ['/workload', 'serve-http'],
    guestTcpPort: 8080,
  });
  const { host, port } = await lease.ready();
  // Probe the application separately; the forwarded port does not prove HTTP readiness.
  console.log(`http://${host}:${port}`);
  await lease.release();
} finally {
  await client.close();
}
```

For a private launcher, replace `socketPath` with `host: { executable, assets, backend, images }`. Use a matching `nestlet-host` binary, absolute paths and a writable cache. The TypeScript `assets` keys are `kernel`, `initramfs`, `bootImage`, `blankDisk`, `cacheDir`, plus optional `mkfsExt4`. Set `backend` to `{ kind: 'qemu' }`, optionally with `qemu` and `qemuImg` executable overrides (Linux x64 with an accessible `/dev/kvm`), or to `{ kind: 'vz', helper }` with the absolute path of the signed `nestlet-vz-helper` (macOS arm64 only; see the [runtime guide](../../docs/runtime/README.md#vz-backend-linux-aarch64-guest-on-apple-silicon), where the backend is documented as run on one Mac only). A backend the host cannot run fails before any process starts, naming the missing requirement. `images` maps IDs to local OCI layout directories. Follow the [runtime fixture instructions](../../docs/runtime/README.md#host-grpc-wire-contract) for guest assets, tools and image requirements. Use a short `TMPDIR` for the Unix socket. No implicit downloads or provisioning.

`lease.status` is the latest observed status, `lease.failed` rejects on a terminal or lost-observation outcome, and `lease.ready({ signal })` waits for a valid IPv4 loopback endpoint. `client.acquire` also accepts `{ signal }`. An aborted acquisition cleans up even if Start may have succeeded. Closing a client releases its leases, stops its private host only after confirmed release, and never stops a borrowed host. If release is unconfirmed, use the workspace ID and socket in the error to investigate; do not infer cleanup or force-stop a retained host. Hard host or process crashes are not covered. The runtime requires trusted local inputs. QEMU/KVM on Linux x86-64 is the only configuration that has been exercised.

## Source layout

- `src/client/` manages the public client's lifetime and active acquisitions.
- `src/workspace/` owns renewal, observation, deadlines and lease cleanup.
- `src/host/` uses an existing local host or owns a private process and socket directory.
- `src/rpc/` maps the generated protobuf definitions in `src/generated/` to the internal host port.

Effect manages asynchronous lifetimes internally. The public entry point only exposes plain TypeScript, Promises and cancellation signals. `architecture.json` records permitted imports; the checker also rejects leaked Effect, gRPC and protobuf types in the public declarations.

## Packed KVM smoke

Copy `test/packed-kvm.mjs` into a clean consumer with the tarball installed. Supply a short, dedicated `TMPDIR` and `NESTLET_CLIENT_SMOKE_INPUT` pointing to JSON with `host.executable`, `host.assets` and `host.images.http`. Use the [Nestlet OCI fixture](../../crates/nestlet-runtime/tests/fixtures/oci/build.sh) as image `http`. Run `node packed-kvm.mjs` and `bun packed-kvm.mjs` separately. The smoke requires QEMU/KVM, fails explicitly when inputs are missing, and verifies renewal and independent teardown with two real workspaces.
