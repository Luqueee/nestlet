import test from 'node:test';
import assert from 'node:assert/strict';
import { fakeHost, stored } from '../../support/machines-host.mjs';

await test('starts machines from a snapshot by handle and by name', async () => {
  const host = await fakeHost();
  try {
    const { machines } = host.client;
    const [snapshot] = await machines.listSnapshots();
    assert.ok(snapshot);
    await machines.builder('a').snapshot(snapshot).start();
    await machines.builder('b').snapshot('ready').start();
    assert.deepEqual(
      host.requests.start.map((r) => [r.snapshot, r.snapshotId, r.diskId, r.cpus]),
      [
        ['s', 's-s', '', undefined],
        ['ready', '', '', undefined],
      ],
    );
  } finally {
    await host.close();
  }
});

await test('createMachine from a snapshot needs a host with disk snapshots', async () => {
  const host = await fakeHost({ negotiate: () => ({ systemDisks: true }) });
  try {
    await assert.rejects(host.client.machines.createMachine({ snapshot: 'ready' }), {
      kind: 'failed-precondition',
    });
    assert.equal(host.requests.start.length, 0);
  } finally {
    await host.close();
  }
});

await test('lists every page of snapshots', async () => {
  const host = await fakeHost({
    listSnapshots: (r) =>
      r.pageToken === ''
        ? { snapshots: [stored('a')], nextPageToken: 'more' }
        : { snapshots: [stored('b', 'm-2', 's-b', false)], nextPageToken: '' },
  });
  try {
    const all = await host.client.machines.listSnapshots();
    assert.deepEqual(
      all.map((s) => [s.name, s.containsMemory]),
      [
        ['a', true],
        ['b', false],
      ],
    );
    assert.ok(Object.isFrozen(all));
  } finally {
    await host.close();
  }
});
