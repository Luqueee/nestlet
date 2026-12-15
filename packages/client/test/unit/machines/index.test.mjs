import test from 'node:test';
import assert from 'node:assert/strict';
import { status } from '@grpc/grpc-js';
import { MachineError, Network, UnsupportedHostError } from '../../../dist/index.js';
import { MachineState } from '../../../dist/generated/machines_pb.js';
import { Fail, fakeHost, field, kind } from '../../support/machines-host.mjs';

const UNAVAILABLE = status.UNAVAILABLE;

await test('negotiates, opens a disk and drives a machine through its life', async () => {
  const host = await fakeHost();
  try {
    const { machines } = host.client;
    assert.deepEqual(await machines.negotiate(), {
      systemDisks: true,
      bridgeNetwork: true,
      bridges: ['br0'],
      defaultBridge: 'br0',
      natNetwork: true,
      liveDiskCapture: true,
      memoryCheckpoint: true,
      volumes: true,
      maxVolumeBytes: 1024n * 1024n * 1024n,
      images: false,
      hostId: '',
      maxArchiveBytes: 0n,
      imagePull: false,
      registries: [],
      machineLeaseMs: 0,
      files: false,
      maxFileBytes: 0,
      build: false,
      commit: false,
      buildNetworks: [],
      maxContextBytes: 0,
    });
    const disk = await machines.openDisk('base');
    assert.deepEqual(disk, { kind: 'system-disk', id: 'base', parentId: 'root', digest: 'ab12' });
    const machine = await machines
      .builder('web')
      .system(disk)
      .cpus(2)
      .memoryMiB(512)
      .network(Network.bridge('br0').dhcp())
      .start();
    assert.equal(machine.id, 'm-1');
    assert.equal(machine.name, 'web');
    assert.equal(machine.state, 'running');
    const [start] = host.requests.start;
    assert.ok(start);
    assert.equal(start.diskId, 'base');
    assert.equal(start.cpus, 2);
    assert.equal(start.memoryMib, 512);
    assert.equal(start.network.bridge, 'br0');
    assert.match(start.requestId, /^[0-9a-f-]{36}$/);

    const result = await machine.exec('echo ok', { timeoutMs: 5000, maxOutputBytes: 10 });
    assert.deepEqual(result.exitCode, 3);
    assert.equal(result.signal, undefined);
    assert.deepEqual([...result.stdout], [111, 107]);
    assert.equal(result.stdoutTruncated, true);
    assert.equal(result.stderrTruncated, false);
    await machine.exec(['ls', '-l']);
    const execs = host.requests.exec;
    assert.equal(execs[0].shell, 'echo ok');
    assert.deepEqual(execs[0].argv, []);
    assert.equal(execs[0].timeoutMs, 5000);
    assert.equal(execs[0].maxOutputBytes, 10);
    assert.deepEqual(execs[1].argv, ['ls', '-l']);
    assert.equal(execs[1].shell, '');

    await machine.stop();
    assert.equal(machine.state, 'stopped');
    const sealed = await machine.seal('gen-2');
    assert.deepEqual(sealed, {
      kind: 'system-disk',
      id: 'gen-2',
      parentId: 'base',
      digest: 'cd34',
    });
    await machine.destroy();
    await machine.destroy();
    assert.equal(machine.state, 'destroyed');
    assert.equal(host.requests.destroy.length, 1);
  } finally {
    await host.close();
  }
});

await test('reports a signal outcome and rejects transport failures', async () => {
  const host = await fakeHost({
    exec: (r) => {
      if (r.argv[0] === 'boom') throw new Fail(status.DEADLINE_EXCEEDED);
      return { outcome: { case: 'signal', value: 9 } };
    },
  });
  try {
    const machine = await host.client.machines
      .builder()
      .system('base')
      .cpus(1)
      .memoryMiB(1)
      .start();
    const killed = await machine.exec(['x']);
    assert.equal(killed.signal, 9);
    assert.equal(killed.exitCode, undefined);
    await assert.rejects(machine.exec(['boom']), (error) => {
      assert.ok(error instanceof MachineError);
      assert.equal(error.kind, 'deadline-exceeded');
      assert.ok(!error.message.includes('secret'));
      return true;
    });
  } finally {
    await host.close();
  }
});

await test('validates builders before sending anything', async () => {
  const host = await fakeHost();
  try {
    const { machines } = host.client;
    assert.throws(() => machines.builder(''), field('name'));
    assert.throws(() => machines.builder().cpus(0), field('cpus'));
    assert.throws(() => machines.builder().cpus(1.5), field('cpus'));
    assert.throws(() => machines.builder().memoryMiB(0), field('memoryMiB'));
    assert.throws(() => machines.builder().system(''), field('system'));
    // @ts-expect-error a disk id or SystemDisk is required
    assert.throws(() => machines.builder().system({ id: 'base' }), field('system'));
    // @ts-expect-error only a plan from Network or 'dhcp' is accepted
    assert.throws(() => machines.builder().network({ bridge: 'br0' }), field('network'));
    assert.throws(() => Network.bridge(''), field('network'));
    await assert.rejects(machines.builder().cpus(1).memoryMiB(1).start(), field('system'));
    await assert.rejects(machines.openDisk(''), field('diskId'));
    assert.deepEqual(host.order, []);
    const machine = await machines.builder().system('b').cpus(1).memoryMiB(1).start();
    await assert.rejects(machine.exec([]), field('command'));
    await assert.rejects(machine.exec(''), field('command'));
    await assert.rejects(machine.exec('x', { timeoutMs: 0 }), field('timeoutMs'));
    await assert.rejects(machine.exec('x', { maxOutputBytes: -1 }), field('maxOutputBytes'));
    await assert.rejects(machine.seal(''), field('diskId'));
    assert.deepEqual(host.order, ['Negotiate', 'Start']);
  } finally {
    await host.close();
  }
});

await test('retries start once on UNAVAILABLE with the same request id', async () => {
  /** @type {Map<string, string>} */
  const started = new Map();
  let attempts = 0;
  const host = await fakeHost({
    start: (r) => {
      attempts++;
      const id = started.get(r.requestId) ?? `m-${started.size + 1}`;
      started.set(r.requestId, id);
      if (attempts === 1) throw new Fail(UNAVAILABLE);
      return { machineId: id, state: MachineState.RUNNING };
    },
  });
  try {
    const machine = await host.client.machines.builder().system('b').cpus(1).memoryMiB(1).start();
    assert.equal(machine.id, 'm-1');
    const ids = host.requests.start.map((r) => r.requestId);
    assert.equal(ids.length, 2);
    assert.equal(ids[0], ids[1]);
    assert.equal(started.size, 1);
  } finally {
    await host.close();
  }
});

await test('does not retry other failures or a second UNAVAILABLE', async () => {
  const host = await fakeHost({
    start: (r) => {
      throw new Fail(r.diskId === 'dup' ? status.ALREADY_EXISTS : UNAVAILABLE);
    },
  });
  try {
    const { machines } = host.client;
    await assert.rejects(
      machines.builder().system('dup').cpus(1).memoryMiB(1).start(),
      kind('already-exists'),
    );
    assert.equal(host.requests.start.length, 1);
    await assert.rejects(
      machines.builder().system('down').cpus(1).memoryMiB(1).start(),
      kind('unavailable'),
    );
    assert.equal(host.requests.start.length, 3);
  } finally {
    await host.close();
  }
});

const unimplemented = () => {
  throw new Fail(status.UNIMPLEMENTED);
};

await test('turns UNIMPLEMENTED into UnsupportedHostError without starting anything', async () => {
  const host = await fakeHost({ negotiate: unimplemented, openDisk: unimplemented });
  try {
    const { machines } = host.client;
    await assert.rejects(machines.negotiate(), UnsupportedHostError);
    await assert.rejects(machines.openDisk('base'), UnsupportedHostError);
    await assert.rejects(
      machines.builder().system('base').cpus(1).memoryMiB(1).start(),
      UnsupportedHostError,
    );
    assert.equal(host.requests.start.length, 0);
  } finally {
    await host.close();
  }
});

await test('asyncDispose destroys the machine when the scope throws', async () => {
  const host = await fakeHost();
  try {
    await assert.rejects(async () => {
      await using machine = await host.client.machines
        .builder()
        .system('b')
        .cpus(1)
        .memoryMiB(1)
        .start();
      assert.equal(machine.state, 'running');
      throw new Error('scope failed');
    }, /scope failed/);
    assert.equal(host.requests.destroy.length, 1);
  } finally {
    await host.close();
  }
});

await test('closing the client destroys machines that are still live', async () => {
  const host = await fakeHost();
  const machine = await host.client.machines.builder().system('b').cpus(1).memoryMiB(1).start();
  await host.client.close();
  assert.equal(machine.state, 'destroyed');
  assert.equal(host.requests.destroy.length, 1);
  await host.close();
});

/** @param {import('../../../dist/index.js').NestletClient} client */
const started = (client) => client.machines.builder('src').system('b').cpus(1).memoryMiB(1).start();

await test('forks by object, name and id into independent machines', async () => {
  let n = 0;
  const host = await fakeHost({
    fork: (r) => ({ machineId: `c-${++n}`, name: r.name, state: MachineState.RUNNING }),
  });
  try {
    const { machines } = host.client;
    const source = await started(host.client);
    const a = await source.fork();
    const b = await machines.fork(source, { name: 'b' });
    const c = await machines.fork('src');
    const d = await machines.fork('m-1');
    assert.deepEqual([a.id, b.id, c.id, d.id], ['c-1', 'c-2', 'c-3', 'c-4']);
    assert.equal(a.name, undefined);
    assert.equal(b.name, 'b');
    assert.ok([a, b, c, d].every((m) => m.state === 'running' && m !== source));
    assert.deepEqual(
      host.requests.fork.map((r) => r.source),
      ['m-1', 'm-1', 'src', 'm-1'],
    );
    assert.equal(new Set(host.requests.fork.map((r) => r.requestId)).size, 4);
    // Destroying one side never reaches the other.
    await source.destroy();
    await a.destroy();
    assert.deepEqual(
      host.requests.destroy.map((r) => r.machineId),
      ['m-1', 'c-1'],
    );
    assert.equal(b.state, 'running');
  } finally {
    await host.close();
  }
});

await test('fork inherits by sending zero and sends overrides and the network plan', async () => {
  const host = await fakeHost();
  try {
    const source = await started(host.client);
    await source.fork();
    await source.fork({
      name: 'c',
      cpus: 4,
      memoryMiB: 2048,
      network: Network.bridge('br0').dhcp(),
    });
    const [plain, full] = host.requests.fork;
    assert.ok(plain && full);
    assert.equal(plain.cpus, 0);
    assert.equal(plain.memoryMib, 0);
    assert.equal(plain.name, '');
    assert.equal(plain.network, undefined);
    assert.equal(full.name, 'c');
    assert.equal(full.cpus, 4);
    assert.equal(full.memoryMib, 2048);
    assert.equal(full.network?.bridge, 'br0');
  } finally {
    await host.close();
  }
});

await test('fork rejects wrong sources and options before sending anything', async () => {
  const host = await fakeHost();
  try {
    const { machines } = host.client;
    const source = await started(host.client);
    const disk = await machines.openDisk('base');
    // @ts-expect-error a SystemDisk is not a machine
    await assert.rejects(machines.fork(disk), field('source'));
    // @ts-expect-error neither is a number
    await assert.rejects(machines.fork(7), field('source'));
    await assert.rejects(machines.fork(''), field('source'));
    await assert.rejects(source.fork({ name: '' }), field('name'));
    await assert.rejects(source.fork({ cpus: 0 }), field('cpus'));
    await assert.rejects(source.fork({ memoryMiB: 1.5 }), field('memoryMiB'));
    // @ts-expect-error only a plan from Network or 'dhcp' is accepted
    await assert.rejects(source.fork({ network: { bridge: 'br0' } }), field('network'));
    assert.equal(host.requests.fork.length, 0);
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
  await test(`maps fork ${name} without exposing the host text`, async () => {
    const host = await fakeHost({
      fork: () => {
        throw new Fail(code);
      },
    });
    try {
      await assert.rejects(host.client.machines.fork('x'), (error) => {
        assert.ok(kind(name)(error));
        assert.ok(!String(error.message).includes('secret'));
        return true;
      });
      assert.equal(host.requests.fork.length, 1);
    } finally {
      await host.close();
    }
  });
}

await test('retries fork once on UNAVAILABLE with the same request id and never otherwise', async () => {
  let attempts = 0;
  const host = await fakeHost({
    fork: (r) => {
      if (r.source === 'down' || ++attempts === 1) throw new Fail(UNAVAILABLE);
      return { machineId: 'c-1', state: MachineState.RUNNING };
    },
  });
  try {
    const { machines } = host.client;
    assert.equal((await machines.fork('src')).id, 'c-1');
    const [first, second] = host.requests.fork;
    assert.equal(host.requests.fork.length, 2);
    assert.equal(first?.requestId, second?.requestId);
    await assert.rejects(machines.fork('down'), kind('unavailable'));
    assert.equal(host.requests.fork.length, 4);
  } finally {
    await host.close();
  }
});

await test('fork sends no request when live capture is unsupported or the handle is terminal', async () => {
  const unsupported = await fakeHost({
    negotiate: () => ({ systemDisks: true, liveDiskCapture: false }),
  });
  try {
    const source = await started(unsupported.client);
    await assert.rejects(source.fork(), kind('failed-precondition'));
    await assert.rejects(unsupported.client.machines.fork('src'), kind('failed-precondition'));
    assert.equal(unsupported.requests.fork.length, 0);
  } finally {
    await unsupported.close();
  }
  const host = await fakeHost();
  try {
    const stopped = await started(host.client);
    await stopped.stop();
    await assert.rejects(stopped.fork(), kind('failed-precondition'));
    await assert.rejects(host.client.machines.fork(stopped), kind('failed-precondition'));
    const gone = await started(host.client);
    await gone.destroy();
    await assert.rejects(gone.fork(), kind('failed-precondition'));
    assert.equal(host.requests.fork.length, 0);
  } finally {
    await host.close();
  }
});

await test('await using destroys the child and closing the client destroys children', async () => {
  const host = await fakeHost();
  try {
    const source = await started(host.client);
    {
      await using child = await source.fork();
      assert.equal(child.state, 'running');
    }
    assert.deepEqual(
      host.requests.destroy.map((r) => r.machineId),
      ['m-fork'],
    );
    const kept = await source.fork();
    await host.client.close();
    assert.equal(kept.state, 'destroyed');
    assert.equal(source.state, 'destroyed');
  } finally {
    await host.close();
  }
});
