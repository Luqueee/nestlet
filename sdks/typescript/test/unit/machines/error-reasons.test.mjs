import test from 'node:test';
import assert from 'node:assert/strict';
import { Metadata, status } from '@grpc/grpc-js';
import { MachineError } from '../../../dist/index.js';
import { errorReasonKinds } from '../../../dist/facade/errors_reasons.js';
import { hostRpcError } from '../../../dist/rpc/reason.js';
import { Fail, fakeHost } from '../../support/machines-host.mjs';

/** The wire code a failure of each generic reason has; specific reasons use FAILED_PRECONDITION. */
const generic = /** @type {Record<string, status>} */ ({
  invalid_argument: status.INVALID_ARGUMENT,
  not_found: status.NOT_FOUND,
  already_exists: status.ALREADY_EXISTS,
  resource_exhausted: status.RESOURCE_EXHAUSTED,
  deadline_exceeded: status.DEADLINE_EXCEEDED,
  unavailable: status.UNAVAILABLE,
});

/** @param {Fail | undefined} failure */
async function kindOf(failure) {
  const host = await fakeHost({
    openDisk: () => {
      throw failure;
    },
  });
  try {
    return await host.client.machines.openDisk('b').then(
      () => assert.fail('the call fails'),
      (/** @type {unknown} */ error) => {
        assert.ok(error instanceof MachineError);
        return error;
      },
    );
  } finally {
    await host.close();
  }
}

await test('rewording a host message with the same reason changes no kind', async () => {
  for (const [reason, expected] of Object.entries(errorReasonKinds)) {
    if (reason === 'unspecified') continue;
    const code = generic[reason] ?? status.FAILED_PRECONDITION;
    const kinds = new Set();
    // Words of other reasons, empty text and secrets say nothing: only the reason is read.
    for (const message of [
      'volume in use: data',
      'address already in use: x on y',
      'incompatible snapshot: cpu',
      'network not configured: duplicate address',
      'unsupported capability: build',
      '',
    ]) {
      const error = await kindOf(new Fail(code, message, reason, { property: 'cpu' }));
      kinds.add(error.kind);
      assert.equal(error.message, `Machine openDisk failed: ${expected} (gRPC ${code})`);
      assert.equal(error.reason, reason);
      assert.deepEqual(error.metadata, { property: 'cpu' });
    }
    assert.deepEqual([...kinds], [expected], reason);
  }
});

await test('a refused pull names the image and never the host text', async () => {
  const image = 'docker.io/library/app:latest';
  for (const [code, reason, message] of /** @type {const} */ ([
    [
      status.PERMISSION_DENIED,
      'registry_denied',
      `Machine openDisk failed: registry-denied (gRPC 7): ${image} does not exist or the host has no access to it`,
    ],
    [
      status.NOT_FOUND,
      'image_not_found_in_registry',
      `Machine openDisk failed: image-not-found-in-registry (gRPC 5): ${image} does not exist`,
    ],
  ])) {
    const error = await kindOf(new Fail(code, 'secret', reason, { image }));
    assert.equal(error.message, message);
  }
});

await test('a host that reports no reason maps to the generic kinds', async () => {
  for (const [code, expected] of /** @type {const} */ ([
    [status.INVALID_ARGUMENT, 'invalid-argument'],
    [status.NOT_FOUND, 'not-found'],
    [status.ALREADY_EXISTS, 'already-exists'],
    [status.RESOURCE_EXHAUSTED, 'resource-exhausted'],
    [status.FAILED_PRECONDITION, 'failed-precondition'],
    [status.DEADLINE_EXCEEDED, 'deadline-exceeded'],
    [status.UNAVAILABLE, 'unavailable'],
    [status.INTERNAL, 'internal'],
    [status.UNKNOWN, 'internal'],
    [status.PERMISSION_DENIED, 'internal'],
  ])) {
    // An old host's refusals carry their words but no reason.
    const error = await kindOf(new Fail(code, 'volume in use: data'));
    assert.equal(error.kind, expected);
    assert.equal(error.code, code);
  }
});

await test('a reason this client does not know is read as the plain kind of its code', async () => {
  const error = await kindOf(new Fail(status.NOT_FOUND, 'x', 'a_reason_from_a_newer_host'));
  assert.equal(error.kind, 'not-found');
});

await test('details that are not an ErrorInfo are no details', () => {
  const metadata = new Metadata();
  metadata.set('grpc-status-details-bin', Buffer.from([0xff, 0x01, 0x02]));
  const error = hostRpcError({ code: status.FAILED_PRECONDITION, details: 'x', metadata });
  assert.equal(error.reason, undefined);
  assert.equal(error.code, status.FAILED_PRECONDITION);
  assert.equal(error.detail, 'x');
});
