// Runs the client against the built `nestlet-host` through a borrowed socket. No guest boots:
// the host gets placeholder assets and a stand-in for QEMU that fails or hangs.
import assert from 'node:assert/strict';
import { setTimeout as sleep } from 'node:timers/promises';
import { nodeTest } from 'tinfra/node-test';
import t from '#project';
import { createNestletClient } from '../../dist/index.js';
import { HostRpcError } from '../../dist/rpc/connection.js';

const test = t.test(nodeTest);
const workload = { imageId: 'img', argv: ['/x'], guestTcpPort: 8080 };
const INVALID_ARGUMENT = 3;

/** @param {import('@nestlet/client').NestletClient} client */
async function unknownImage(client) {
  return assert.rejects(
    client.acquire({ ...workload, imageId: 'missing' }),
    (error) => error instanceof HostRpcError && error.code === INVALID_ARGUMENT,
  );
}

test(
  'an unknown image is an invalid-argument host error',
  { timeout: 20_000, needs: ['fakeHost'] },
  async ({ fakeHost }) => {
    const host = await fakeHost('exit 1');
    const client = createNestletClient({ socketPath: host.socket });
    try {
      await unknownImage(client);
    } finally {
      await client.close();
    }
  },
);

test(
  'a start that fails in the host reports its failure kind and releases',
  { timeout: 30_000, needs: ['fakeHost'] },
  async ({ fakeHost }) => {
    const host = await fakeHost('exit 1');
    const client = createNestletClient({ socketPath: host.socket });
    try {
      const lease = await client.acquire(workload);
      await assert.rejects(lease.failed, /host reported preparation/);
      assert.equal(lease.status.primaryFailure, 'preparation');
      await lease.release();
      assert.equal(lease.status.state, 'released');
      assert.equal(host.child.exitCode, null, 'a failed workspace must not stop the host');
    } finally {
      await client.close();
    }
  },
);

test(
  'a host that dies mid-lease fails the lease and close reports the unconfirmed release',
  { timeout: 60_000, needs: ['fakeHost'] },
  async ({ fakeHost }) => {
    const host = await fakeHost('exec sleep 30');
    const client = createNestletClient({ socketPath: host.socket });
    const lease = await client.acquire(workload);
    await sleep(1500); // longer than the lease, so renewal is what keeps it alive
    assert.equal(lease.status.state, 'starting');
    assert.ok(host.child.pid);
    process.kill(-host.child.pid, 'SIGKILL');
    await assert.rejects(
      Promise.race([lease.failed, sleep(10_000, undefined, { ref: false }).then(() => 'hung')]),
      /Workspace/,
    );
    // Release cannot be confirmed with the host gone: close retries for up to 15 s, then names the lease.
    const outcome = await Promise.race([
      client.close().then(
        () => 'closed',
        (/** @type {unknown} */ error) => error,
      ),
      sleep(30_000, undefined, { ref: false }).then(() => 'hung'),
    ]);
    assert.ok(outcome instanceof AggregateError, `close ended as ${String(outcome)}`);
    assert.ok(
      outcome.errors.some((error) =>
        String(error.message).includes(`Workspace release unconfirmed (${lease.id}`),
      ),
    );
  },
);

test(
  'an aborted acquire rejects and leaves the host usable',
  { timeout: 20_000, needs: ['fakeHost'] },
  async ({ fakeHost }) => {
    const host = await fakeHost('exec sleep 30');
    const client = createNestletClient({ socketPath: host.socket });
    try {
      const controller = new AbortController();
      const pending = client.acquire(workload, { signal: controller.signal });
      controller.abort();
      await assert.rejects(
        pending,
        (error) => error instanceof Error && error.name === 'AbortError',
      );
      await unknownImage(client);
    } finally {
      await client.close();
    }
  },
);

test(
  'closing a client never stops a borrowed host',
  { timeout: 20_000, needs: ['fakeHost'] },
  async ({ fakeHost }) => {
    const host = await fakeHost('exit 1');
    const first = createNestletClient({ socketPath: host.socket });
    await unknownImage(first);
    await first.close();
    assert.equal(host.child.exitCode, null);
    const second = createNestletClient({ socketPath: host.socket });
    try {
      await unknownImage(second);
    } finally {
      await second.close();
    }
  },
);
