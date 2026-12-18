import { test } from 'node:test';
import assert from 'node:assert/strict';
import { managedClient } from '../../dist/client/index.js';

await test('a client that is never used never connects, and closing it twice is safe', async () => {
  let connects = 0;
  const client = managedClient(async () => {
    connects++;
    throw new Error('unexpected connect');
  });
  await client.close();
  await client.close();
  assert.equal(connects, 0);
});

await test('a failed connection is retried by the next call', async () => {
  let connects = 0;
  const client = managedClient(async () => {
    connects++;
    throw new Error('host unavailable');
  });
  await assert.rejects(client.machines.negotiate());
  await assert.rejects(client.machines.negotiate());
  assert.equal(connects, 2);
  await client.close();
});
