import test from 'node:test';
import assert from 'node:assert/strict';
import { status } from '@grpc/grpc-js';
import { MachineError } from '../../../dist/index.js';
import { MachineState } from '../../../dist/generated/machines_pb.js';
import { SnapshotKind } from '../../../dist/generated/snapshot_pb.js';
import { Fail, fakeHost, field, kind } from '../../support/machines-host.mjs';

const UNAVAILABLE = status.UNAVAILABLE;

const failing = (/** @type {import('@grpc/grpc-js').StatusObject['code']} */ code) => () => {
  throw new Fail(code);
};

const detail = (
  /** @type {string} */ text,
  /** @type {string | undefined} */ reason,
  /** @type {Record<string, string>} */ metadata = {},
) =>
  fakeHost({
    restore: () => {
      throw new Fail(status.FAILED_PRECONDITION, text, reason, metadata);
    },
  });

/** @param {import('../../../dist/index.js').NestletClient} client */
const started = (client) => client.machines.builder('src').system('b').cpus(1).memoryMiB(1).start();

await test('snapshots by object, id and name and returns frozen plain data', async () => {
  const host = await fakeHost();
  try {
    const { machines } = host.client;
    const source = await started(host.client);
    const a = await source.snapshot('a', { memory: true, timeoutMs: 9000 });
    const b = await machines.snapshot(source, 'b');
    const c = await machines.snapshot('src', 'c');
    const d = await machines.snapshot('m-1', 'd');
    assert.deepEqual(
      host.requests.snapshot.map((r) => [r.source, r.name, r.timeoutMs, r.kind]),
      [
        ['m-1', 'a', 9000, SnapshotKind.MEMORY],
        ['m-1', 'b', 0, SnapshotKind.DISK],
        ['src', 'c', 0, SnapshotKind.DISK],
        ['m-1', 'd', 0, SnapshotKind.DISK],
      ],
    );
    assert.equal(new Set(host.requests.snapshot.map((r) => r.requestId)).size, 4);
    assert.deepEqual(
      [a, b, c, d].map((s) => s.name),
      ['a', 'b', 'c', 'd'],
    );
    assert.deepEqual(a, {
      kind: 'snapshot',
      name: 'a',
      id: 's-a',
      sourceMachineId: 'm-1',
      diskId: 'base',
      createdAt: new Date(1_700_000_000_000),
      cpus: 2,
      memoryMiB: 512,
      compatibility: { qemu: '11.0', cpu: 'host' },
      containsMemory: true,
      sizeBytes: 4096,
    });
    assert.ok(Object.isFrozen(a) && Object.isFrozen(a.compatibility));
    assert.equal('remove' in a, false);
    assert.deepEqual(
      [b, c, d].map((s) => s.containsMemory),
      [false, false, false],
    );
    assert.equal(source.state, 'running');
  } finally {
    await host.close();
  }
});

await test('opens and removes snapshots by object and name without replay', async () => {
  const host = await fakeHost();
  try {
    const { machines } = host.client;
    const opened = await machines.openSnapshot('s');
    assert.equal(opened.kind, 'snapshot');
    assert.equal((await machines.removeSnapshot(opened)).name, 's');
    assert.equal((await machines.removeSnapshot('t')).name, 't');
    assert.deepEqual(
      host.requests.removeSnapshot.map((r) => r.name),
      ['s', 't'],
    );
    assert.equal(host.requests.openSnapshot.length, 1);
  } finally {
    await host.close();
  }
  const down = await fakeHost({
    openSnapshot: () => {
      throw new Fail(UNAVAILABLE);
    },
    removeSnapshot: () => {
      throw new Fail(UNAVAILABLE);
    },
  });
  try {
    await assert.rejects(down.client.machines.openSnapshot('s'), kind('unavailable'));
    await assert.rejects(down.client.machines.removeSnapshot('s'), kind('unavailable'));
    assert.equal(down.requests.openSnapshot.length, 1);
    assert.equal(down.requests.removeSnapshot.length, 1);
  } finally {
    await down.close();
  }
});

await test('restores by object and by name and reports what stays shared', async () => {
  const host = await fakeHost();
  try {
    const { machines } = host.client;
    const source = await started(host.client);
    assert.equal(source.restored, undefined);
    const snapshot = await source.snapshot('s');
    const a = await machines.restore(snapshot, { name: 'r', startTimeoutMs: 7000 });
    const b = await machines.restore('s');
    assert.equal(a.state, 'running');
    assert.equal(a.name, 'r');
    assert.deepEqual(a.restored, {
      clockRefreshed: true,
      sharedIdentity: ['machine-id', 'boot-id'],
    });
    assert.ok(Object.isFrozen(a.restored));
    assert.equal(b.name, undefined);
    assert.deepEqual(
      host.requests.restore.map((r) => [r.snapshot, r.name, r.startTimeoutMs]),
      [
        ['s', 'r', 7000],
        ['s', '', 0],
      ],
    );
    assert.match(host.requests.restore[0]?.requestId ?? '', /^[0-9a-f-]{36}$/);
  } finally {
    await host.close();
  }
});

await test('a restored machine behaves like any machine', async () => {
  const host = await fakeHost({
    seal: () => {
      throw new Fail(status.FAILED_PRECONDITION);
    },
  });
  try {
    const restored = await host.client.machines.restore('s');
    assert.equal((await restored.exec('true')).exitCode, 3);
    await assert.rejects(restored.seal('gen'), kind('failed-precondition'));
    assert.equal((await restored.snapshot('again')).name, 'again');
    assert.equal((await restored.fork()).state, 'running');
    await restored.stop();
    assert.equal(restored.state, 'stopped');
    await restored.snapshot('late');
    assert.equal(host.requests.snapshot.length, 2);
  } finally {
    await host.close();
  }
});

await test('retries snapshot and restore once with the same request id and never otherwise', async () => {
  let snapshots = 0;
  let restores = 0;
  const host = await fakeHost({
    snapshot: (r) => {
      if (r.name === 'down' || ++snapshots === 1) throw new Fail(UNAVAILABLE);
      return {
        name: r.name,
        id: `s-${r.name}`,
        sourceMachineId: 'm-1',
        containsMemory: true,
        createTime: { seconds: 1n, nanos: 0 },
      };
    },
    restore: (r) => {
      if (r.snapshot === 'down' || ++restores === 1) throw new Fail(UNAVAILABLE);
      return { machine: { machineId: 'm-r', state: MachineState.RUNNING } };
    },
  });
  try {
    const { machines } = host.client;
    assert.equal((await machines.snapshot('src', 'ok')).name, 'ok');
    const [s1, s2] = host.requests.snapshot;
    assert.equal(host.requests.snapshot.length, 2);
    assert.equal(s1?.requestId, s2?.requestId);
    assert.equal((await machines.restore('ok')).id, 'm-r');
    const [r1, r2] = host.requests.restore;
    assert.equal(host.requests.restore.length, 2);
    assert.equal(r1?.requestId, r2?.requestId);
    await assert.rejects(machines.snapshot('src', 'down'), kind('unavailable'));
    assert.equal(host.requests.snapshot.length, 4);
    await assert.rejects(machines.restore('down'), kind('unavailable'));
    assert.equal(host.requests.restore.length, 4);
    const other = host.requests.snapshot[3];
    assert.notEqual(other?.requestId, s1?.requestId);
  } finally {
    await host.close();
  }
});

await test('checks checkpoint capability locally and lets the host reject terminal machines', async () => {
  const unsupported = await fakeHost({
    negotiate: () => ({
      systemDisks: true,
      liveDiskCapture: true,
      memoryCheckpoint: false,
      diskSnapshots: false,
    }),
  });
  try {
    const { machines } = unsupported.client;
    const source = await started(unsupported.client);
    await assert.rejects(source.snapshot('s'), kind('failed-precondition'));
    await assert.rejects(source.snapshot('s', { memory: true }), kind('failed-precondition'));
    await assert.rejects(machines.snapshot('src', 's'), kind('failed-precondition'));
    await assert.rejects(machines.builder().snapshot('s').start(), kind('failed-precondition'));
    await assert.rejects(machines.restore('s'), kind('failed-precondition'));
    assert.deepEqual([unsupported.requests.snapshot, unsupported.requests.restore], [[], []]);
  } finally {
    await unsupported.close();
  }
  const host = await fakeHost({
    snapshot: () => {
      throw new Fail(status.FAILED_PRECONDITION, 'not running', 'failed_precondition');
    },
  });
  try {
    const stopped = await started(host.client);
    await stopped.stop();
    await assert.rejects(stopped.snapshot('s'), {
      kind: 'failed-precondition',
      reason: 'failed_precondition',
    });
    await assert.rejects(host.client.machines.snapshot(stopped, 's'), kind('failed-precondition'));
    const gone = await started(host.client);
    await gone.destroy();
    await assert.rejects(gone.snapshot('s'), kind('failed-precondition'));
    assert.equal(host.requests.snapshot.length, 3);
  } finally {
    await host.close();
  }
});

await test('rejects wrong kinds and bad inputs before sending anything', async () => {
  const host = await fakeHost();
  try {
    const { machines } = host.client;
    const source = await started(host.client);
    const snapshot = await source.snapshot('s');
    const disk = await machines.openDisk('base');
    const image = { kind: 'image', id: 'i', name: 'i' };
    host.requests.snapshot.length = 0;
    // @ts-expect-error a SystemDisk is not a machine
    await assert.rejects(machines.snapshot(disk, 's'), field('source'));
    // @ts-expect-error neither is a Snapshot
    await assert.rejects(machines.snapshot(snapshot, 's'), field('source'));
    // @ts-expect-error nor an image
    await assert.rejects(machines.snapshot(image, 's'), field('source'));
    await assert.rejects(machines.snapshot('', 's'), field('source'));
    await assert.rejects(machines.snapshot('src', ''), field('name'));
    await assert.rejects(source.snapshot(''), field('name'));
    // @ts-expect-error a SystemDisk is not a Snapshot
    await assert.rejects(machines.restore(disk), field('snapshot'));
    // @ts-expect-error a Machine is not a Snapshot
    await assert.rejects(machines.restore(source), field('snapshot'));
    // @ts-expect-error an image is not a Snapshot
    await assert.rejects(machines.restore(image), field('snapshot'));
    await assert.rejects(machines.restore(''), field('snapshot'));
    // @ts-expect-error a SystemDisk is not a Snapshot
    await assert.rejects(machines.removeSnapshot(disk), field('snapshot'));
    await assert.rejects(machines.removeSnapshot(''), field('snapshot'));
    await assert.rejects(machines.openSnapshot(''), field('name'));
    // @ts-expect-error a Snapshot is not a system disk
    assert.throws(() => machines.builder().system(snapshot), field('system'));
    assert.deepEqual(
      [host.requests.snapshot, host.requests.restore, host.requests.removeSnapshot],
      [[], [], []],
    );
    assert.equal(host.requests.openSnapshot.length, 0);
  } finally {
    await host.close();
  }
});

for (const [code, name] of [
  [status.FAILED_PRECONDITION, 'failed-precondition'],
  [status.INVALID_ARGUMENT, 'invalid-argument'],
  [status.NOT_FOUND, 'not-found'],
  [status.ALREADY_EXISTS, 'already-exists'],
]) {
  await test(`maps snapshot operations ${name} without exposing the host text`, async () => {
    const fail = failing(code);
    const host = await fakeHost({
      snapshot: fail,
      openSnapshot: fail,
      removeSnapshot: fail,
      restore: fail,
    });
    try {
      const { machines } = host.client;
      for (const run of [
        () => machines.snapshot('x', 's'),
        () => machines.openSnapshot('s'),
        () => machines.removeSnapshot('s'),
        () => machines.restore('s'),
      ])
        await assert.rejects(run(), (error) => {
          assert.ok(kind(name)(error));
          assert.ok(error instanceof MachineError);
          assert.equal(error.property, undefined);
          assert.ok(!error.message.includes('secret'));
          return true;
        });
    } finally {
      await host.close();
    }
  });
}

await test('maps an incompatible snapshot to its property and nothing else', async () => {
  // The message is reworded and says nothing of the property: the reason and metadata decide.
  const host = await detail('the snapshot no longer fits', 'incompatible_snapshot', {
    property: 'cpu-flags-sha256',
  });
  try {
    await assert.rejects(host.client.machines.restore('s'), (error) => {
      assert.ok(error instanceof MachineError);
      assert.equal(error.kind, 'incompatible-snapshot');
      assert.equal(error.property, 'cpu-flags-sha256');
      assert.equal(error.code, status.FAILED_PRECONDITION);
      assert.ok(!error.message.includes('no longer fits'));
      return true;
    });
  } finally {
    await host.close();
  }
  // A property that is not a plain name never leaves; the kind stays.
  for (const property of ['CPU', 'cpu extra', 'cpu\nmore', '']) {
    const other = await detail('x', 'incompatible_snapshot', { property });
    try {
      await assert.rejects(other.client.machines.restore('s'), (error) => {
        assert.ok(kind('incompatible-snapshot')(error), property);
        assert.equal(error.property, undefined);
        return true;
      });
    } finally {
      await other.close();
    }
  }
  // The old wording alone, under another reason or none (an old host), is a plain failure.
  for (const [reason, metadata] of [
    ['failed_precondition', {}],
    [undefined, {}],
    ['failed_precondition', { property: 'cpu' }],
  ]) {
    const other = await detail('incompatible snapshot: cpu', reason, metadata);
    try {
      await assert.rejects(other.client.machines.restore('s'), (error) => {
        assert.ok(kind('failed-precondition')(error), reason ?? 'no reason');
        assert.equal(error.property, undefined);
        return true;
      });
    } finally {
      await other.close();
    }
  }
});

await test('await using destroys a restored machine and closing the client destroys the rest', async () => {
  const host = await fakeHost();
  try {
    {
      await using restored = await host.client.machines.restore('s');
      assert.equal(restored.state, 'running');
    }
    assert.deepEqual(
      host.requests.destroy.map((r) => r.machineId),
      ['m-restored'],
    );
    const kept = await host.client.machines.restore('s');
    await host.client.close();
    assert.equal(kept.state, 'destroyed');
  } finally {
    await host.close();
  }
});

await test('removing a snapshot never touches machines restored from it', async () => {
  const host = await fakeHost();
  try {
    const { machines } = host.client;
    const restored = await machines.restore('s');
    await machines.removeSnapshot('s');
    assert.equal(restored.state, 'running');
    assert.equal(host.requests.destroy.length, 0);
  } finally {
    await host.close();
  }
});
