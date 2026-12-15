import assert from 'node:assert/strict';
import { readFile, readdir } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { setTimeout as sleep } from 'node:timers/promises';

/** @param {unknown} value @returns {value is Record<string, unknown>} */
function isRecord(value) {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}

/** @param {unknown} value */
function text(value) {
  assert.ok(typeof value === 'string', 'Expected a fixture path');
  return value;
}

/** @param {unknown} input */
function hostFixture(input) {
  assert.ok(isRecord(input) && isRecord(input.host), 'Missing fixture host');
  const { executable, assets, backend, images } = input.host;
  assert.ok(
    isRecord(assets) && isRecord(backend) && backend.kind === 'qemu' && isRecord(images),
    'Missing fixture assets, qemu backend or images',
  );
  return {
    executable: text(executable),
    assets: {
      kernel: text(assets.kernel),
      initramfs: text(assets.initramfs),
      bootImage: text(assets.bootImage),
      blankDisk: text(assets.blankDisk),
      cacheDir: text(assets.cacheDir),
    },
    backend: {
      kind: /** @type {const} */ ('qemu'),
      ...(backend.qemu === undefined ? {} : { qemu: text(backend.qemu) }),
      ...(backend.qemuImg === undefined ? {} : { qemuImg: text(backend.qemuImg) }),
    },
    images: { http: text(images.http) },
  };
}

/** @param {import('@nestlet/client').WorkspaceLease} lease */
async function url(lease) {
  const { host: address, port } = await lease.ready({ signal: AbortSignal.timeout(35_000) });
  assert.equal(address, '127.0.0.1');
  return `http://${address}:${port}/health`;
}

/** @param {string} endpoint */
async function probe(endpoint) {
  const signal = AbortSignal.timeout(10_000);
  while (true) {
    signal.throwIfAborted();
    const response = await fetch(endpoint, { signal, redirect: 'error' }).catch(() => undefined);
    if (response?.ok) {
      assert.equal(await response.text(), 'nestlet client smoke\n');
      return;
    }
    await response?.body?.cancel();
    await sleep(50, undefined, { signal });
  }
}

const inputPath = process.env.NESTLET_CLIENT_SMOKE_INPUT;
if (!inputPath || !process.env.TMPDIR) {
  throw new Error('Set NESTLET_CLIENT_SMOKE_INPUT and a dedicated, short TMPDIR');
}
const host = hostFixture(JSON.parse(await readFile(inputPath, 'utf8')));
const workspace = {
  imageId: 'http',
  argv: ['/workload', 'serve-http'],
  guestTcpPort: 8080,
  env: { EXTRA: 'nestlet client smoke' },
};
const entries = async () => (await readdir(tmpdir())).toSorted((a, b) => a.localeCompare(b));
const initial = await entries();
const { createNestletClient } = await import('@nestlet/client');
const first = createNestletClient({ host });
const second = createNestletClient({ host });
/** @type {unknown[]} */
const errors = [];
try {
  const unused = createNestletClient({ host: { ...host, executable: '/missing/nestlet-host' } });
  await unused.close();
  assert.deepEqual(await entries(), initial);

  const outcomes = await Promise.allSettled([first.acquire(workspace), second.acquire(workspace)]);
  const [a, b] = outcomes.map((outcome) => {
    if (outcome.status === 'rejected') throw outcome.reason;
    return outcome.value;
  });
  assert.ok(a && b);
  const [endpointA, endpointB] = await Promise.all([url(a), url(b)]);
  assert.notEqual(a.id, b.id);
  assert.notEqual(endpointA, endpointB);
  await Promise.all([probe(endpointA), probe(endpointB)]);
  await sleep(3_500); // Longer than the private host's initial lease.
  await a.release();
  assert.equal(a.status.state, 'released');
  await first.close();
  await assert.rejects(fetch(endpointA, { signal: AbortSignal.timeout(2_000) }));
  await probe(endpointB);
  await second.close();
  assert.equal(b.status.state, 'released');
  await assert.rejects(fetch(endpointB, { signal: AbortSignal.timeout(2_000) }));
  assert.deepEqual(await entries(), initial);
} catch (error) {
  errors.push(error);
}
const cleanup = await Promise.allSettled([first.close(), second.close()]);
for (const result of cleanup) {
  if (result.status === 'rejected') errors.push(result.reason);
}
if (errors.length) throw new AggregateError(errors, 'Packed KVM smoke failed');
console.log('Packed client: lazy import, two renewed KVM leases and independent cleanup passed.');
