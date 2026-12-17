import test from 'node:test';
import assert from 'node:assert/strict';
import { status } from '@grpc/grpc-js';
import { MachineError } from '../../../dist/index.js';
import { MachineState, NetworkStatus_State as S } from '../../../dist/generated/machines_pb.js';
import { Fail, fakeHost, field, wire } from '../../support/machines-host.mjs';

const sleep = (/** @type {number} */ ms) => new Promise((resolve) => setTimeout(resolve, ms));

const observation = (
  /** @type {S} */ state,
  /** @type {Record<string, unknown>} */ extra = {},
  at = 1_700_000_000_000n,
) => ({
  state,
  mode: 'dhcp',
  mac: '02:00:00:00:00:01',
  observeTime: { seconds: at / 1000n, nanos: Number(at % 1000n) * 1_000_000 },
  ...extra,
});
const configured = (address = '192.168.77.20', at = 1_700_000_000_000n) =>
  observation(
    S.CONFIGURED,
    { address, prefix: 24, gateway: '192.168.77.1', dns: ['192.168.77.1'] },
    at,
  );
const withNetwork = (
  /** @type {string} */ id,
  /** @type {ReturnType<typeof observation> | undefined} */ network,
  state = MachineState.RUNNING,
) => ({ ...wire(id, state), network });

const start = (/** @type {Awaited<ReturnType<typeof fakeHost>>} */ host) =>
  host.client.machines.builder().system('base').network('dhcp').start();

await test('every wire state maps to the model; only configured exposes an address', async () => {
  const cases = /** @type {const} */ ([
    [S.CONFIGURING, 'configuring'],
    [S.CONFIGURED, 'configured'],
    [S.LOST, 'lost'],
    [S.UNKNOWN, 'unknown'],
  ]);
  for (const [wireState, expected] of cases) {
    // The host should send no address outside CONFIGURED; the SDK drops one that arrives anyway.
    const host = await fakeHost({
      start: () =>
        withNetwork(
          'm-1',
          observation(wireState, {
            address: '192.168.77.20',
            prefix: 24,
            gateway: '192.168.77.1',
            dns: ['9.9.9.9'],
            detail: wireState === S.CONFIGURED ? '' : 'why',
          }),
        ),
    });
    try {
      const machine = await start(host);
      const network = machine.network;
      assert.ok(network);
      assert.equal(network.state, expected);
      assert.equal(network.mode, 'dhcp');
      assert.equal(network.mac, '02:00:00:00:00:01');
      assert.equal(network.observedAt.getTime(), 1_700_000_000_000);
      assert.ok(Object.isFrozen(network) && Object.isFrozen(network.dns));
      if (expected === 'configured') {
        assert.equal(machine.ip, '192.168.77.20');
        assert.deepEqual(
          [network.address, network.prefix, network.gateway, network.dns],
          ['192.168.77.20', 24, '192.168.77.1', ['9.9.9.9']],
        );
        assert.equal(network.detail, undefined);
      } else {
        assert.equal(machine.ip, undefined);
        assert.deepEqual(
          [network.address, network.prefix, network.gateway, network.dns],
          [undefined, undefined, undefined, []],
        );
        assert.equal(network.detail, 'why');
      }
    } finally {
      await host.close();
    }
  }
});

await test('static and nat modes are reported as requested', async () => {
  for (const mode of ['static', 'nat']) {
    const host = await fakeHost({
      start: () => withNetwork('m-1', { ...configured(), mode }),
    });
    try {
      assert.equal((await start(host)).network?.mode, mode);
    } finally {
      await host.close();
    }
  }
});

await test('a machine without a network has none, and a malformed one is refused', async () => {
  const host = await fakeHost();
  try {
    const machine = await host.client.machines.builder().system('base').start();
    assert.equal(machine.network, undefined);
    assert.equal(machine.ip, undefined);
  } finally {
    await host.close();
  }
  const bad = await fakeHost({
    start: () => withNetwork('m-1', { ...configured(), mode: 'bridge' }),
  });
  try {
    await assert.rejects(start(bad), /Invalid Nestlet machine network/);
  } finally {
    await bad.close();
  }
});

await test('refresh reads the host and a lease change replaces the address', async () => {
  let current = configured('192.168.77.20', 1000n);
  const host = await fakeHost({
    start: () => withNetwork('m-1', current),
    inspect: (r) => withNetwork(r.machineId, current),
  });
  try {
    const machine = await start(host);
    assert.equal(machine.ip, '192.168.77.20');
    current = configured('192.168.77.31', 2000n);
    assert.equal(machine.ip, '192.168.77.20', 'no host read, no new observation');
    await machine.refresh();
    assert.equal(machine.ip, '192.168.77.31');
    assert.equal(machine.network?.observedAt.getTime(), 2000);
    current = observation(S.LOST, { detail: 'lease expired' }, 3000n);
    await machine.refresh();
    assert.equal(machine.ip, undefined);
    assert.equal(machine.network?.state, 'lost');
    assert.equal(machine.network?.address, undefined);
    assert.equal(host.requests.inspect.length, 2);
  } finally {
    await host.close();
  }
});

await test('a status the host has not observed (no time) is read and replaces the last one', async () => {
  const unobserved = {
    state: S.UNKNOWN,
    mode: 'dhcp',
    mac: '02:00:00:00:00:01',
    detail: 'the machine is not running',
  };
  let current = /** @type {Record<string, unknown>} */ (configured());
  const host = await fakeHost({
    start: () => withNetwork('m-1', configured()),
    inspect: (r) => ({ ...wire(r.machineId, MachineState.STOPPED), network: current }),
  });
  try {
    const machine = await start(host);
    current = unobserved;
    await machine.refresh();
    assert.equal(machine.network?.state, 'unknown');
    assert.equal(machine.network?.observedAt, undefined);
    assert.equal(machine.network?.detail, 'the machine is not running');
  } finally {
    await host.close();
  }
});

await test('refresh without a network clears it, and a host failure keeps the last observation', async () => {
  let reply = /** @type {'none' | 'fail'} */ ('none');
  const host = await fakeHost({
    start: () => withNetwork('m-1', configured()),
    inspect: (r) => {
      if (reply === 'fail') throw new Fail(status.UNAVAILABLE);
      return wire(r.machineId, MachineState.RUNNING);
    },
  });
  try {
    const machine = await start(host);
    reply = 'fail';
    await assert.rejects(machine.refresh(), (e) => e instanceof MachineError);
    assert.equal(machine.ip, '192.168.77.20');
    reply = 'none';
    await machine.refresh();
    assert.equal(machine.network, undefined);
    assert.equal(machine.ip, undefined);
  } finally {
    await host.close();
  }
});

await test('an older observation never replaces a newer one', async () => {
  let current = configured('192.168.77.31', 5000n);
  const host = await fakeHost({
    start: () => withNetwork('m-1', configured('192.168.77.20', 1000n)),
    inspect: (r) => withNetwork(r.machineId, current),
  });
  try {
    const machine = await start(host);
    await machine.refresh();
    assert.equal(machine.ip, '192.168.77.31');
    current = configured('192.168.77.20', 1000n);
    await machine.refresh();
    assert.equal(machine.ip, '192.168.77.31');
    assert.equal(machine.network?.observedAt.getTime(), 5000);
  } finally {
    await host.close();
  }
});

await test('the owner stream carries the observation; a message without one leaves it', async () => {
  const host = await fakeHost({
    start: () => withNetwork('m-1', configured('192.168.77.20', 1000n)),
    own: () => withNetwork('m-1', configured('192.168.77.31', 2000n)),
  });
  try {
    const machine = await start(host);
    for (let waited = 0; machine.ip !== '192.168.77.31'; waited += 10) {
      assert.ok(waited < 3000, 'the observation of the stream was not taken');
      await sleep(10);
    }
    host.owners[0]?.send({ ...wire('m-1', MachineState.RUNNING), network: undefined });
    await sleep(100);
    assert.equal(machine.ip, '192.168.77.31');
    assert.equal(machine.state, 'running');
  } finally {
    await host.close();
  }
});

await test('a stopped or destroyed machine exposes no address', async () => {
  const host = await fakeHost({
    start: () => withNetwork('m-1', configured()),
    stop: (r) => withNetwork(r.machineId, configured(), MachineState.STOPPED),
    destroy: (r) => withNetwork(r.machineId, configured(), MachineState.DESTROYED),
  });
  try {
    const machine = await start(host);
    assert.equal(machine.ip, '192.168.77.20');
    await machine.stop();
    assert.equal(machine.ip, undefined);
    assert.equal(machine.network?.state, 'unknown');
    assert.equal(machine.network?.address, undefined);
    await machine.destroy();
    assert.equal(machine.ip, undefined);
  } finally {
    await host.close();
  }
});

await test('fork and restore replies carry the observation', async () => {
  const host = await fakeHost({
    fork: () => withNetwork('m-fork', configured('192.168.77.40')),
    restore: () => ({
      machine: withNetwork('m-restored', configured('192.168.77.41')),
      clockRefreshed: true,
      sharedIdentity: [],
    }),
  });
  try {
    const source = await host.client.machines.builder().system('base').start();
    assert.equal((await source.fork({ network: 'dhcp' })).ip, '192.168.77.40');
    assert.equal((await host.client.machines.restore('s')).ip, '192.168.77.41');
  } finally {
    await host.close();
  }
});

await test('networkTimeoutMs reaches the start wire and is bounded', async () => {
  const host = await fakeHost();
  try {
    const plan = () => host.client.machines.builder().system('base').network('dhcp');
    await plan().start();
    await plan().networkTimeoutMs(0).start();
    await plan().networkTimeoutMs(45_000).start();
    await plan().networkTimeoutMs(600_000).start();
    assert.deepEqual(
      host.requests.start.map((r) => r.networkTimeoutMs),
      [0, 0, 45_000, 600_000],
    );
    for (const bad of [-1, 1.5, Number.NaN])
      assert.throws(() => plan().networkTimeoutMs(bad), field('networkTimeoutMs'));
    assert.equal(host.requests.start.length, 4);
  } finally {
    await host.close();
  }
});

const timeout = (/** @type {string} */ detail) =>
  new Fail(status.DEADLINE_EXCEEDED, detail, 'network_timeout');

await test('a network timeout is network-timeout with the host detail', async () => {
  const host = await fakeHost({
    start: () => {
      throw timeout('duplicate address');
    },
    fork: () => {
      throw timeout('no lease');
    },
    restore: () => {
      throw timeout('no lease');
    },
  });
  try {
    await assert.rejects(
      start(host),
      (e) =>
        e instanceof MachineError &&
        e.kind === 'network-timeout' &&
        e.detail === 'duplicate address' &&
        !e.message.includes('duplicate'),
    );
    await assert.rejects(
      host.client.machines.restore('s'),
      (e) => e instanceof MachineError && e.kind === 'network-timeout' && e.detail === 'no lease',
    );
  } finally {
    await host.close();
  }
  const other = await fakeHost({
    start: () => {
      throw new Fail(status.DEADLINE_EXCEEDED, 'boot did not finish', 'deadline_exceeded');
    },
  });
  try {
    await assert.rejects(
      start(other),
      (e) => e instanceof MachineError && e.kind === 'deadline-exceeded' && e.detail === undefined,
    );
  } finally {
    await other.close();
  }
});
