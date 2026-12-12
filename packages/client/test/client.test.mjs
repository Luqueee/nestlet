import { test } from 'node:test';
import assert from 'node:assert/strict';
import { managedClient } from '../dist/client/index.js';
import { HostRpcError } from '../dist/rpc/connection.js';

const options = { imageId: 'image', argv: [], guestTcpPort: 80 };
const running = { state: 'running', endpoint: { host: '127.0.0.1', port: 1234 } };
const released = { state: 'released' };
/** @returns {PromiseWithResolvers<import('../dist/rpc/connection.js').HostConnection>} */
function connectionGate() {
  return Promise.withResolvers();
}

/** @returns {PromiseWithResolvers<import('../dist/model.js').WorkspaceStatus>} */
function statusGate() {
  return Promise.withResolvers();
}

/** @returns {PromiseWithResolvers<void>} */
function notification() {
  return Promise.withResolvers();
}
function host(overrides = {}) {
  const starts = [],
    releases = [],
    closes = [];
  return {
    starts,
    releases,
    closes,
    socketPath: '/tmp/test.sock',
    async start(id) {
      starts.push(id);
      return running;
    },
    async startMacos(id) {
      starts.push(id);
      return { state: 'running' };
    },
    async inspect() {
      return running;
    },
    async renew() {
      return 10000;
    },
    async release(id) {
      releases.push(id);
      return released;
    },
    async close(value) {
      closes.push(value);
    },
    ...overrides,
  };
}

await test('shares a lazy host, independent leases and idempotent close', async () => {
  const connection = host();
  let count = 0;
  const client = managedClient(async () => {
    count++;
    return connection;
  });
  assert.equal(count, 0);
  const [a, b] = await Promise.all([client.acquire(options), client.acquire(options)]);
  assert.equal(count, 1);
  assert.notEqual(a.id, b.id);
  assert.deepEqual(await a.ready(), running.endpoint);
  await Promise.all([a.release(), a.release()]);
  assert.equal(a.status.state, 'released');
  assert.deepEqual(connection.releases, [a.id]);
  await Promise.all([client.close(), client.close()]);
  assert.deepEqual(connection.releases, [a.id, b.id]);
  assert.deepEqual(connection.closes, [{ retain: false }]);
  await assert.rejects(client.acquire(options), /closed/);
});

await test('cancelling one acquisition does not abort a shared connection', async () => {
  const gate = connectionGate(),
    connection = host(),
    controller = new AbortController();
  const client = managedClient(() => gate.promise);
  const first = client.acquire(options, { signal: controller.signal });
  const second = client.acquire(options);
  controller.abort();
  gate.resolve(connection);
  await assert.rejects(first, { name: 'AbortError' });
  const active = await second;
  assert.equal(connection.starts.length, 1);
  await active.release();
  await client.close();
});

await test('closing waits for an in-flight connection and never starts a workspace afterward', async () => {
  const gate = connectionGate(),
    connection = host();
  const client = managedClient(() => gate.promise);
  const acquisition = client.acquire(options);
  const closing = client.close();
  await assert.rejects(acquisition, /closed/);
  gate.resolve(connection);
  await closing;
  assert.deepEqual(connection.starts, []);
  assert.deepEqual(connection.closes, [{ retain: false }]);
});

await test('lost start is cleaned by the same UUID even after cancellation', async () => {
  const started = statusGate(),
    observed = notification();
  const connection = host({
    async start(id) {
      this.starts.push(id);
      observed.resolve();
      return started.promise;
    },
  });
  const client = managedClient(async () => connection),
    controller = new AbortController();
  const acquisition = client.acquire(options, { signal: controller.signal });
  await observed.promise;
  controller.abort();
  await assert.rejects(acquisition, { name: 'AbortError' });
  assert.deepEqual(connection.releases, connection.starts);
  started.resolve(running);
  await client.close();
});

await test('unconfirmed cleanup preserves both failures and retains host', async () => {
  const connection = host({
    async start(id) {
      this.starts.push(id);
      throw new HostRpcError(14);
    },
    async release(id) {
      this.releases.push(id);
      throw new HostRpcError(7);
    },
  });
  const client = managedClient(async () => connection);
  await assert.rejects(client.acquire(options), (error) => {
    if (!(error instanceof AggregateError) || error.errors.length !== 2) return false;
    /** @type {unknown} */
    const cleanup = error.errors[1];
    return cleanup instanceof Error && /release unconfirmed/.test(cleanup.message);
  });
  await assert.rejects(
    client.close(),
    (error) => error instanceof AggregateError && error.errors.length === 1,
  );
  assert.deepEqual(connection.releases, connection.starts);
  assert.deepEqual(connection.closes, [{ retain: true }]);
});

await test('retries retryable release errors and intermediate status', async () => {
  let calls = 0;
  const connection = host({
    async release(id) {
      this.releases.push(id);
      calls++;
      if (calls === 1) throw new HostRpcError(14);
      return calls === 2 ? { state: 'cleanup-failed', cleanupFailure: 'cleanup failed' } : released;
    },
  });
  const client = managedClient(async () => connection);
  const active = await client.acquire(options);
  await active.release();
  assert.equal(calls, 3);
  await client.close();
});

await test('close cancels an in-flight start and waits for release', async () => {
  const started = notification(),
    releasing = statusGate(),
    releaseStarted = notification();
  const connection = host({
    async start(id) {
      this.starts.push(id);
      started.resolve();
      /** @type {Promise<never>} */
      const pending = new Promise(() => {});
      return pending;
    },
    async release(id) {
      this.releases.push(id);
      releaseStarted.resolve();
      return releasing.promise;
    },
  });
  const client = managedClient(async () => connection);
  const acquisition = client.acquire(options);
  await started.promise;
  const closing = client.close();
  await releaseStarted.promise;
  assert.deepEqual(connection.closes, []);
  releasing.resolve(released);
  await assert.rejects(acquisition, /closed/);
  await closing;
  assert.deepEqual(connection.starts, connection.releases);
  assert.deepEqual(connection.closes, [{ retain: false }]);
});

await test('release failure is idempotent and keeps the host alive', async () => {
  const connection = host({
    async release(id) {
      this.releases.push(id);
      throw new HostRpcError(7);
    },
  });
  const client = managedClient(async () => connection);
  const active = await client.acquire(options);
  await assert.rejects(active.release(), /release unconfirmed/);
  await assert.rejects(active.release(), /release unconfirmed/);
  assert.deepEqual(connection.releases, [active.id]);
  await assert.rejects(
    client.close(),
    (error) => error instanceof AggregateError && error.errors.length === 1,
  );
  assert.deepEqual(connection.closes, [{ retain: true }]);
});

await test('interrupts active renewal before starting independent release', async () => {
  const renewalStarted = notification();
  /** @type {AbortSignal | undefined} */
  let renewedSignal;
  const connection = host({
    /** @param {string} _id @param {AbortSignal} signal */
    async renew(_id, signal) {
      renewedSignal = signal;
      renewalStarted.resolve();
      /** @type {Promise<never>} */
      const pending = new Promise(() => {});
      return pending;
    },
    /** @param {string} id @param {AbortSignal} signal */
    async release(id, signal) {
      assert.equal(renewedSignal?.aborted, true);
      assert.equal(signal.aborted, false);
      this.releases.push(id);
      return released;
    },
  });
  const client = managedClient(async () => connection);
  const active = await client.acquire(options);
  await renewalStarted.promise;
  await active.release();
  await client.close();
  assert.deepEqual(connection.releases, [active.id]);
});

await test('ready cancellation does not release a preparing workspace', async () => {
  const connection = host({
    async start() {
      return { state: 'starting' };
    },
    async inspect() {
      return { state: 'starting' };
    },
  });
  const client = managedClient(async () => connection);
  const active = await client.acquire(options);
  const controller = new AbortController();
  const ready = active.ready({ signal: controller.signal });
  controller.abort();
  await assert.rejects(ready, { name: 'AbortError' });
  assert.deepEqual(connection.releases, []);
  await client.close();
});

await test('renews during preparation and observes terminal and lost states', async () => {
  let renewals = 0;
  const connection = host({
    async start() {
      return { state: 'starting' };
    },
    async renew() {
      renewals++;
      return 10000;
    },
    async inspect() {
      return { state: 'failed' };
    },
  });
  const client = managedClient(async () => connection);
  const active = await client.acquire(options);
  await assert.rejects(active.failed, /Workspace is failed/);
  assert.ok(renewals > 0);
  await assert.rejects(active.ready(), /Workspace is failed/);
  await client.close();
  const lostHost = host({
    async inspect() {
      throw new Error('secret');
    },
  });
  const lostClient = managedClient(async () => lostHost);
  const lost = await lostClient.acquire(options);
  await assert.rejects(lost.failed, /observation lost/);
  await lostClient.close();
});

await test('macOS lease starts without an endpoint and shares the Start lifecycle', async () => {
  const connection = host();
  const client = managedClient(async () => connection);
  const lease = await client.acquireMacos({ bundleId: 'macos', argv: ['/bin/true'] });
  assert.deepEqual(lease.status, { state: 'running' });
  assert.deepEqual(connection.starts, [lease.id]);
  await client.close();
  assert.deepEqual(connection.releases, [lease.id]);
});

await test('macOS start failure cleans up and surfaces the RPC error', async () => {
  const connection = host({
    async startMacos() {
      throw new HostRpcError(3);
    },
  });
  const client = managedClient(async () => connection);
  await assert.rejects(
    client.acquireMacos({ bundleId: 'unknown', argv: [] }),
    (error) => error instanceof HostRpcError && error.code === 3,
  );
  assert.equal(connection.releases.length, 1);
});
