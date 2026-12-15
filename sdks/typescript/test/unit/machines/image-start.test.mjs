import test from 'node:test';
import assert from 'node:assert/strict';
import { status } from '@grpc/grpc-js';
import { MachineConfigError, Network } from '../../../dist/index.js';
import { Machine } from '../../../dist/entry.js';
import { Fail, field, kind } from '../../support/machines-host.mjs';
import { archive, hostId, imageHost, imageMachineHandlers } from '../../support/images-host.mjs';

/** Passes a value of the wrong type where the SDK expects a handle. @param {unknown} value */
const loose = (value) => value;

/** @param {(context: { host: Awaited<ReturnType<typeof imageHost>>, digest: string, image: import('../../../dist/index.js').Image }) => Promise<void>} body */
async function withImage(body) {
  const host = await imageHost(undefined, imageMachineHandlers);
  try {
    const digest = host.catalog.seed(archive(100), 'app:1');
    const [image] = await host.client.machines.listImages();
    assert.ok(image);
    await body({ host, digest, image });
  } finally {
    await host.close();
  }
}

/** The image form's request with the defaults of the system form. @param {{ image?: { hostId: string, reference: string }, diskId: string, cpus: number, memoryMib: number, network?: unknown, mounts: unknown[] } | undefined} request @param {string} host @param {string} reference */
function assertImageRequest(request, host, reference) {
  assert.equal(request?.image?.hostId, host);
  assert.equal(request?.image?.reference, reference);
  assert.deepEqual(
    [request?.diskId, request?.cpus, request?.memoryMib, request?.network, request?.mounts.length],
    ['', 1, 512, undefined, 0],
  );
}

await test('a handle and a tag start equivalent machines; the handle pins its digest', async () => {
  await withImage(async ({ host, digest, image }) => {
    const { machines } = host.client;
    const byHandle = await machines.builder('a').image(image).start();
    const byTag = await machines.builder('b').image('app:1').start();
    assert.equal(byHandle.imageDigest, digest);
    assert.equal(byTag.imageDigest, digest);
    const [first, second] = host.requests.start;
    assertImageRequest(first, hostId, digest);
    assertImageRequest(second, '', 'app:1');
  });
});

await test('a system-disk machine has no imageDigest', async () => {
  await withImage(async ({ host }) => {
    const machine = await host.client.machines.builder().system('base').start();
    assert.equal(machine.imageDigest, undefined);
    assert.equal(host.requests.start[0]?.image, undefined);
  });
});

/** @param {(host: Awaited<ReturnType<typeof imageHost>>, digest: string, image: import('../../../dist/index.js').Image) => Promise<void>} body */
const viaEntry = (body) =>
  withImage(async ({ host, digest, image }) => {
    process.env.NESTLET_SOCKET = host.socket;
    try {
      await body(host, digest, image);
    } finally {
      delete process.env.NESTLET_SOCKET;
      await host.client.close();
    }
  });

await test('the entry point starts from a handle or { image } with the options', async () => {
  await viaEntry(async (host, digest, image) => {
    const byHandle = await Machine.start(image, { cpus: 2, memory: '1GiB', name: 'web' });
    const byRef = await Machine.start({ image: 'app:1' }, { cpus: 2, memory: '1GiB' });
    assert.equal(byHandle.imageDigest, digest);
    assert.equal(byRef.imageDigest, digest);
    const [a, b] = host.requests.start;
    assert.equal(a?.cpus, 2);
    assert.equal(a?.memoryMib, 1024);
    assert.equal(a?.name, 'web');
    assert.equal(b?.cpus, 2);
    assert.equal(b?.image?.reference, 'app:1');
  });
});

await test('the entry point keeps a bare string a disk id and rejects wrong kinds', async () => {
  await viaEntry(async (host, _digest, image) => {
    const byDisk = await Machine.start('base');
    assert.equal(byDisk.imageDigest, undefined);
    assert.equal(host.requests.start[0]?.diskId, 'base');
    assert.equal(host.requests.start[0]?.image, undefined);
    await assert.rejects(Machine.start(loose({ image: 5 })), field('image'));
    await assert.rejects(Machine.start(loose(byDisk)), field('system'));
    await assert.rejects(Machine.start(loose({ ...image, kind: 'volume' })), field('system'));
    assert.equal(host.requests.start.length, 1);
  });
});

await test('both, or neither, of system and image is rejected before any request', async () => {
  await withImage(async ({ host }) => {
    const { machines } = host.client;
    await assert.rejects(machines.builder().system('base').image('app:1').start(), field('image'));
    await assert.rejects(machines.builder().image('app:1').system('base').start(), field('image'));
    await assert.rejects(machines.builder().cpus(1).start(), field('system'));
    assert.equal(host.requests.start.length, 0);
  });
});

await test('network and mounts with an image are rejected before any request', async () => {
  await withImage(async ({ host }) => {
    const { machines } = host.client;
    const plan = Network.bridge('br0').dhcp();
    await assert.rejects(machines.builder().image('app:1').network(plan).start(), field('network'));
    await assert.rejects(machines.builder().network(plan).image('app:1').start(), field('network'));
    await assert.rejects(
      machines.builder().image('app:1').mount('v', '/data').start(),
      field('mounts'),
    );
    assert.equal(host.requests.start.length, 0);
  });
});

await test('a wrong kind of value is rejected by the image form and the system form', async () => {
  await withImage(async ({ host, image }) => {
    const { machines } = host.client;
    const machine = await machines.builder().system('base').start();
    assert.throws(() => machines.builder().image(loose(machine)), field('image'));
    assert.throws(() => machines.builder().image(loose({ kind: 'snapshot' })), field('image'));
    assert.throws(() => machines.builder().image(''), field('image'));
    assert.throws(() => machines.builder().system(loose(image)), field('system'));
  });
});

await test('an image handle issued by another host is rejected before the start', async () => {
  await withImage(async ({ host, image }) => {
    const stale = { ...image, hostId: 'other-host' };
    await assert.rejects(host.client.machines.builder().image(stale).start(), (error) => {
      return error instanceof MachineConfigError && error.field === 'image';
    });
    assert.equal(host.requests.start.length, 0);
  });
});

await test('an unknown image is not-found', async () => {
  await withImage(async ({ host }) => {
    await assert.rejects(host.client.machines.builder().image('nope:1').start(), kind('not-found'));
  });
});

await test('a host refusal of network or mounts is unsupported-for-image-machines', async () => {
  const host = await imageHost(undefined, {
    start: () => {
      throw new Fail(
        status.FAILED_PRECONDITION,
        'unsupported for image machines: network',
        'unsupported_for_image_machines',
      );
    },
  });
  try {
    await assert.rejects(
      host.client.machines.builder().image('app:1').start(),
      kind('unsupported-for-image-machines'),
    );
  } finally {
    await host.close();
  }
});

await test('seal, fork and snapshot of an image machine are unsupported-for-image-machines', async () => {
  await withImage(async ({ host }) => {
    const machine = await host.client.machines.builder().image('app:1').start();
    const refused = kind('unsupported-for-image-machines');
    await assert.rejects(machine.seal('next'), refused);
    await assert.rejects(machine.fork(), refused);
    await assert.rejects(machine.snapshot('s'), refused);
    assert.equal(machine.state, 'running');
  });
});
