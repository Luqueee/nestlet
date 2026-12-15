import test from 'node:test';
import assert from 'node:assert/strict';
import { status } from '@grpc/grpc-js';
import { InvalidReferenceError, MachineError } from '../../../dist/index.js';
import { commitHost, digest } from '../../support/commit-host.mjs';
import { Fail, field, kind } from '../../support/machines-host.mjs';

/** @param {import('../../../dist/index.js').NestletClient} client */
const started = (client) => client.machines.builder('src').system('b').cpus(1).memoryMiB(1).start();

/** @param {import('@grpc/grpc-js').status} code @param {string} [message] @param {string} [reason] */
const failing = (code, message, reason) => () => {
  throw new Fail(code, message, reason);
};

await test('commits by handle, id and name and returns an image handle', async () => {
  const host = await commitHost();
  try {
    const machine = await started(host.client);
    const image = await machine.commit('base:1');
    await host.client.machines.commitMachine(machine, 'b:2');
    await host.client.machines.commitMachine('src', 'c:3');
    assert.deepEqual(
      host.commits.map((r) => [r.machineId, r.tag]),
      [
        ['m-1', 'base:1'],
        ['m-1', 'b:2'],
        ['src', 'c:3'],
      ],
    );
    assert.equal(image.kind, 'image');
    assert.equal(image.hostId, 'host-1');
    assert.equal(image.digest, digest);
    assert.deepEqual(image.tags, ['base:1']);
    assert.equal(machine.state, 'running');
  } finally {
    await host.close();
  }
});

await test('a host without commit is refused before any request', async () => {
  const host = await commitHost(undefined, { commit: false });
  try {
    const machine = await started(host.client);
    await assert.rejects(machine.commit('base:1'), kind('unsupported-capability'));
    assert.equal(host.commits.length, 0);
  } finally {
    await host.close();
  }
});

await test('invalid input is rejected before any request', async () => {
  const host = await commitHost();
  try {
    const machine = await started(host.client);
    const { machines } = host.client;
    for (const tag of ['', undefined, 7]) {
      // @ts-expect-error deliberately wrong
      await assert.rejects(machine.commit(tag), field('tag'));
    }
    // @ts-expect-error deliberately wrong
    await assert.rejects(
      machines.commitMachine(undefined, 'a:1'),
      (e) => e instanceof InvalidReferenceError,
    );
    // @ts-expect-error deliberately wrong
    await assert.rejects(
      machines.commitMachine({ id: 'x' }, 'a:1'),
      (e) => e instanceof InvalidReferenceError,
    );
    assert.equal(host.commits.length, 0);
    await machine.stop();
    await assert.rejects(machine.commit('base:1'), kind('failed-precondition'));
    assert.equal(host.commits.length, 0);
  } finally {
    await host.close();
  }
});

await test('every host status maps to its kind and only commit exposes the host text', async () => {
  const cases = /** @type {const} */ ([
    [
      status.FAILED_PRECONDITION,
      'unsupported capability: commit (no build VM)',
      'unsupported_capability',
      'unsupported-capability',
    ],
    [
      status.FAILED_PRECONDITION,
      'machine is not running',
      'failed_precondition',
      'failed-precondition',
    ],
    [status.ABORTED, 'layer computation failed: boom', 'commit_failed', 'commit-failed'],
    [status.INVALID_ARGUMENT, 'invalid tag', 'invalid_argument', 'invalid-argument'],
    [status.NOT_FOUND, 'unknown machine', 'not_found', 'not-found'],
    [status.DEADLINE_EXCEEDED, 'too slow', 'deadline_exceeded', 'deadline-exceeded'],
    [status.RESOURCE_EXHAUSTED, 'no space', 'resource_exhausted', 'resource-exhausted'],
  ]);
  for (const [code, message, reason, expected] of cases) {
    const host = await commitHost(failing(code, message, reason));
    try {
      const machine = await started(host.client);
      await assert.rejects(machine.commit('base:1'), (error) => {
        assert.ok(error instanceof MachineError);
        assert.equal(error.operation, 'commitMachine');
        assert.equal(error.kind, expected);
        assert.equal(error.detail, message);
        return true;
      });
    } finally {
      await host.close();
    }
  }
});

await test('detail is bounded and control characters are replaced', async () => {
  const host = await commitHost(failing(status.ABORTED, `a\u001b[31m\tb\n${'x'.repeat(70_000)}`));
  try {
    const machine = await started(host.client);
    await assert.rejects(machine.commit('base:1'), (error) => {
      assert.ok(error instanceof MachineError);
      assert.ok(error.detail?.startsWith('a\ufffd[31m\tb\nx'));
      assert.equal(error.detail?.length, 64 * 1024);
      return true;
    });
  } finally {
    await host.close();
  }
});

await test('aborting the signal cancels the call', async () => {
  const gate = Promise.withResolvers();
  const held = gate.promise;
  const host = await commitHost(() => held);
  try {
    const machine = await started(host.client);
    const controller = new AbortController();
    const pending = machine.commit('base:1', { signal: controller.signal });
    while (host.commits.length === 0) await new Promise((r) => setTimeout(r, 10));
    controller.abort();
    await assert.rejects(pending);
    while (host.state.cancelled === 0) await new Promise((r) => setTimeout(r, 10));
    await assert.rejects(machine.commit('x:1', { signal: AbortSignal.abort() }));
  } finally {
    gate.resolve(undefined);
    await host.close();
  }
});
