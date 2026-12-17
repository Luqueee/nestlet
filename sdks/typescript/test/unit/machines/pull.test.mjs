import test from 'node:test';
import assert from 'node:assert/strict';
import { status } from '@grpc/grpc-js';
import { MachineError } from '../../../dist/index.js';
import { Fail, kind } from '../../support/machines-host.mjs';
import { create } from '@bufbuild/protobuf';

import { fakeHost } from '../../support/machines-host.mjs';
import { definition, failure, hostId } from '../../support/images-host.mjs';
import { methods } from '../../support/methods.mjs';

/** @import { MessageInitShape } from '@bufbuild/protobuf' */
/** @typedef {{ reference: string, platform: string }} PullRequest */

const image = {
  hostId,
  digest: `sha256:${'a'.repeat(64)}`,
  tags: ['docker.io/library/debian:12'],
  sizeBytes: 123n,
  os: 'linux',
  architecture: 'amd64',
};
const negotiate = (/** @type {object} */ more = {}) => ({
  systemDisks: true,
  images: true,
  hostId,
  imagePull: true,
  registries: ['docker.io', 'registry.example:5000'],
  ...more,
});

/**
 * A fake host whose PullImage runs `pull`; `pulls` records what it was asked.
 * @param {(request: PullRequest) => MessageInitShape<typeof methods.pullImage.output> | Promise<MessageInitShape<typeof methods.pullImage.output>>} pull
 * @param {object} [caps]
 */
async function withHost(pull, caps) {
  /** @type {PullRequest[]} */
  const pulls = [];
  const state = { cancelled: 0 };
  const method = methods;
  const host = await fakeHost(
    { negotiate: () => negotiate(caps) },
    {
      definitions: { PullImage: definition(method.pullImage, false, false) },
      implementations: {
        PullImage: async (
          /** @type {{ request: PullRequest, on: (event: string, listener: () => void) => void }} */ call,
          /** @type {(error: object | null, reply?: object) => void} */ callback,
        ) => {
          const { reference, platform } = call.request;
          pulls.push({ reference, platform });
          call.on('cancelled', () => (state.cancelled += 1));
          try {
            callback(null, create(method.pullImage.output, await pull({ reference, platform })));
          } catch (error) {
            if (!(error instanceof Fail)) throw error;
            callback(failure(error));
          }
        },
      },
    },
  );
  return Object.assign(host, { pulls, state });
}

/** Passes a value of the wrong type where the SDK expects a string. @param {unknown} value */
const loose = (value) => value;

const deferred = () => Promise.withResolvers();

await test('pull returns the host image and sends reference and platform', async () => {
  const host = await withHost(() => image);
  try {
    const pulled = await host.client.machines.pullImage('docker.io/library/debian:12', {
      platform: 'linux/amd64',
    });
    assert.equal(pulled.kind, 'image');
    assert.equal(pulled.hostId, hostId);
    assert.deepEqual(pulled.tags, ['docker.io/library/debian:12']);
    assert.equal(Object.isFrozen(pulled), true);
    await host.client.machines.pullImage('debian:12');
    assert.deepEqual(host.pulls, [
      { reference: 'docker.io/library/debian:12', platform: 'linux/amd64' },
      { reference: 'debian:12', platform: '' },
    ]);
  } finally {
    await host.close();
  }
});

await test('pull sends registry policy to the host and rejects malformed input locally', async () => {
  const host = await withHost(({ reference }) => {
    if (!reference.startsWith('registry.example:5000/'))
      throw new Fail(status.PERMISSION_DENIED, 'registry refused', 'registry_not_permitted');
    return image;
  });
  const off = await withHost(() => image, { imagePull: false, registries: [] });
  try {
    const { machines } = host.client;
    const bad = async (/** @type {unknown} */ ref, /** @type {unknown} */ platform) =>
      machines.pullImage(loose(ref), { platform: loose(platform) });
    for (const ref of ['', 5, 'a'.repeat(256), 'a\nb', 'a\u0000b'])
      await assert.rejects(bad(ref, undefined), { field: 'reference' });
    // The host checks the platform string; only a wrong type is refused here.
    for (const platform of [5])
      await assert.rejects(bad('debian', platform), { field: 'platform' });
    for (const ref of ['ghcr.io/o/r:1', 'localhost/r', 'localhost:5000/r', 'registry.example/r'])
      await assert.rejects(machines.pullImage(ref), kind('registry-not-permitted'));
    await machines.pullImage('registry.example:5000/r:1');
    assert.deepEqual(
      host.pulls.map((p) => p.reference),
      [
        'ghcr.io/o/r:1',
        'localhost/r',
        'localhost:5000/r',
        'registry.example/r',
        'registry.example:5000/r:1',
      ],
    );
    await assert.rejects(off.client.machines.pullImage('debian'), kind('failed-precondition'));
    assert.equal(off.pulls.length, 0);
  } finally {
    await host.close();
    await off.close();
  }
});

await test('each host status maps to its kind without host text', async () => {
  /** @type {{ code: import('@grpc/grpc-js').status, message: string, kind: string }[]} */
  const cases = [
    { code: status.NOT_FOUND, message: 'secret host detail', kind: 'image-not-found-in-registry' },
    { code: status.PERMISSION_DENIED, message: 'secret refusal', kind: 'registry-denied' },
    {
      code: status.PERMISSION_DENIED,
      message: 'this host does not permit secret',
      kind: 'registry-not-permitted',
    },
    { code: status.UNAVAILABLE, message: 'secret host detail', kind: 'unavailable' },
    {
      code: status.INVALID_ARGUMENT,
      message: 'image verification failed: secret',
      kind: 'image-verification-failed',
    },
    { code: status.INVALID_ARGUMENT, message: 'secret invalid', kind: 'invalid-argument' },
    { code: status.FAILED_PRECONDITION, message: 'secret none', kind: 'failed-precondition' },
    { code: status.RESOURCE_EXHAUSTED, message: 'secret busy', kind: 'resource-exhausted' },
    { code: status.DEADLINE_EXCEEDED, message: 'secret slow', kind: 'deadline-exceeded' },
  ];
  let next = 0;
  const host = await withHost(() => {
    const failing = cases[next++];
    if (!failing) throw new Error('unexpected pull');
    // The reason is the kind's own name, with underscores.
    throw new Fail(failing.code, failing.message, failing.kind.replaceAll('-', '_'));
  });
  try {
    for (const { kind: expected } of cases)
      await assert.rejects(host.client.machines.pullImage('debian'), (error) => {
        assert.ok(error instanceof MachineError && error.kind === expected);
        assert.doesNotMatch(error.message, /secret/);
        return true;
      });
  } finally {
    await host.close();
  }
});

await test('aborting a pull cancels the call', async () => {
  const arrived = deferred();
  const open = deferred();
  const host = await withHost(async () => {
    arrived.resolve(undefined);
    await open.promise;
    return image;
  });
  try {
    const controller = new AbortController();
    const pending = host.client.machines.pullImage('debian', { signal: controller.signal });
    await arrived.promise;
    controller.abort();
    await assert.rejects(pending);
    open.resolve(undefined);
    await new Promise((resolve) => setTimeout(resolve, 50));
    assert.equal(host.state.cancelled, 1);
  } finally {
    open.resolve(undefined);
    await host.close();
  }
});
